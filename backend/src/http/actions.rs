//! Ações do dashboard (benchmarks, orquestrador, visão, contas) — port dos
//! handlers `handleBenchmarksAction`/`handleOrchestratorAction`/
//! `handleVisionAction` e da rota de contas de `backend/http.ts`.

use super::orchestrated::{run_benchmark, BenchmarkResultRow};
use super::proxy::{fast_failover_policy, ProxyCore, ProxySource};
use crate::http::types::HttpResponse;
use crate::models::{adapter, ModelId, VisionModelId};
use crate::proxy::benchmarks::BenchmarkFilter;
use crate::proxy::errors::UpstreamError;
use crate::proxy::keys::plan_key_sync;
use crate::proxy::transports::nvidia_api::NvidiaApiSource;
use crate::proxy::signal::AbortSignal;
use crate::telemetry::{ItemKind as TelemetryItemKind, TelemetryRun};
use serde_json::{json, Value};
use std::sync::Arc;

fn err(status: i64, message: &str) -> HttpResponse {
    let (code, body) = crate::proxy::protocol::error_response_body(false, status, message);
    HttpResponse::json_value(code, &body)
}

fn read_benchmarks(proxy: &ProxyCore, filter: &BenchmarkFilter, limit: i64) -> Value {
    let rows = proxy
        .dashboard
        .as_ref()
        .map(|d| d.state().timings(limit))
        .unwrap_or_default();
    let mut snapshot = serde_json::to_value(crate::proxy::benchmarks::build_benchmark_snapshot(&rows, filter))
        .unwrap_or(Value::Null);
    if let Some(obj) = snapshot.as_object_mut() {
        obj.insert(
            "benchmark_running".to_string(),
            json!(*proxy.benchmark_running.lock().unwrap()),
        );
    }
    snapshot
}

pub async fn handle_benchmarks_action(proxy: &Arc<ProxyCore>, input: &Value) -> HttpResponse {
    let action = input.get("action").and_then(|a| a.as_str()).unwrap_or("");
    if action == "reset" {
        if let Some(d) = &proxy.dashboard {
            d.state().reset_timings();
        }
        proxy.log_line_pub("info", "Histórico de benchmarks zerado", None, None);
        return HttpResponse::json_value(200, &json!({"ok": true, "benchmarks": read_benchmarks(proxy, &BenchmarkFilter::default(), 500)})).no_store();
    }
    if action == "run" {
        let mut requested: Vec<ModelId> = Vec::new();
        let mut has_requested = false;
        if let Some(model) = input.get("model") {
            if !model.is_null() && model != &json!("") && model != &json!("all") {
                match model.as_str().and_then(ModelId::from_id) {
                    Some(m) => {
                        requested = vec![m];
                        has_requested = true;
                    }
                    None => return err(400, "Modelo inválido para benchmark."),
                }
            }
        } else if let Some(models) = input.get("models").and_then(|m| m.as_array()) {
            has_requested = true;
            for item in models {
                match item.as_str().and_then(ModelId::from_id) {
                    Some(m) => requested.push(m),
                    None => return err(400, &format!("Modelo inválido para benchmark: {}", js_string(item))),
                }
            }
        }
        let raw_rounds = module_rounds(input);
        let Some(rounds) = raw_rounds else {
            return err(400, "Quantidade de rodadas deve ser um inteiro entre 1 e 5.");
        };
        if !has_requested {
            requested = Vec::new();
        }
        match run_benchmark(proxy, requested, rounds).await {
            Ok(results) => {
                proxy.log_line_pub(
                    "info",
                    &format!("Benchmark de latência concluído ({} execuções)", results.len()),
                    None,
                    None,
                );
                HttpResponse::json_value(
                    200,
                    &json!({"ok": true, "results": serde_json::to_value(&results).unwrap_or(Value::Null), "benchmarks": read_benchmarks(proxy, &BenchmarkFilter::default(), 500)}),
                )
                .no_store()
            }
            Err(e) => err(e.status(), e.message()),
        }
    } else {
        err(400, "Ação inválida.")
    }
}

fn module_rounds(input: &Value) -> Option<i64> {
    match input.get("count") {
        None => Some(1),
        Some(v) => {
            let n = v.as_f64()?;
            if n.fract() == 0.0 && (1..=5).contains(&(n as i64)) {
                Some(n as i64)
            } else {
                None
            }
        }
    }
}

fn js_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        _ => "[object Object]".to_string(),
    }
}

fn orchestrator_snapshot_value(proxy: &ProxyCore) -> Value {
    serde_json::to_value(proxy.orchestrator.snapshot(
        &proxy.available_models_list(),
        &|m| proxy.gate.has_available_slot(crate::models::AnyModel::Playground(m)),
        *proxy.benchmark_running.lock().unwrap(),
        chrono::Utc::now().timestamp_millis(),
    ))
    .unwrap_or(Value::Null)
}

pub async fn handle_orchestrator_action(proxy: &Arc<ProxyCore>, input: &Value) -> HttpResponse {
    let action = input.get("action").and_then(|a| a.as_str()).unwrap_or("");
    match action {
        "configure" => {
            let patch = input.get("config").unwrap_or(input);
            match proxy.orchestrator.configure(patch) {
                Ok(_) => {
                    proxy.log_line_pub("info", "Configuração do orquestrador atualizada", None, None);
                    HttpResponse::json_value(200, &json!({"ok": true, "orchestrator": orchestrator_snapshot_value(proxy)})).no_store()
                }
                Err(e) => err(400, &e),
            }
        }
        "benchmark" => {
            let mut requested: Vec<ModelId> = Vec::new();
            if let Some(models) = input.get("models") {
                let Some(arr) = models.as_array() else {
                    return err(400, "Lista de modelos inválida.");
                };
                for item in arr {
                    match item.as_str().and_then(ModelId::from_id) {
                        Some(m) => requested.push(m),
                        None => return err(400, &format!("Modelo inválido para benchmark: {}", js_string(item))),
                    }
                }
            }
            match run_benchmark(proxy, requested, 1).await {
                Ok(results) => {
                    proxy.log_line_pub(
                        "info",
                        &format!("Benchmark do orquestrador concluído ({} modelos)", results.len()),
                        None,
                        None,
                    );
                    HttpResponse::json_value(
                        200,
                        &json!({"ok": true, "results": serde_json::to_value(&results).unwrap_or(Value::Null), "orchestrator": orchestrator_snapshot_value(proxy)}),
                    )
                    .no_store()
                }
                Err(e) => err(e.status(), e.message()),
            }
        }
        "reset_metrics" => {
            proxy.orchestrator.reset_metrics();
            proxy.log_line_pub("info", "Métricas do orquestrador zeradas", None, None);
            HttpResponse::json_value(200, &json!({"ok": true, "orchestrator": orchestrator_snapshot_value(proxy)})).no_store()
        }
        "reset_circuit" => {
            let model_value = input.get("model");
            let mut model: Option<ModelId> = None;
            if let Some(m) = model_value {
                if !m.is_null() {
                    match m.as_str().and_then(ModelId::from_id) {
                        Some(parsed) => model = Some(parsed),
                        None => return err(400, "Modelo inválido."),
                    }
                }
            }
            proxy.orchestrator.reset_circuit(model);
            proxy.log_line_pub(
                "info",
                "Circuito do orquestrador reaberto",
                None,
                model.map(crate::models::AnyModel::Playground),
            );
            HttpResponse::json_value(200, &json!({"ok": true, "orchestrator": orchestrator_snapshot_value(proxy)})).no_store()
        }
        _ => err(400, "Ação inválida."),
    }
}

pub async fn handle_vision_action(proxy: &Arc<ProxyCore>, input: &Value) -> HttpResponse {
    let action = input.get("action").and_then(|a| a.as_str()).unwrap_or("");
    match action {
        "configure" => {
            let patch = input.get("config").unwrap_or(input);
            match proxy.vision.configure(patch) {
                Ok(_) => {
                    proxy.log_line_pub("info", "Configuração de visão atualizada", None, None);
                    HttpResponse::json_value(200, &json!({"ok": true, "vision": serde_json::to_value(proxy.vision.snapshot()).unwrap_or(Value::Null)})).no_store()
                }
                Err(e) => err(400, &e),
            }
        }
        "benchmark" => {
            let mut requested: Vec<VisionModelId> = Vec::new();
            if let Some(models) = input.get("models") {
                let Some(arr) = models.as_array() else {
                    return err(400, "Lista de modelos de visão inválida.");
                };
                for item in arr {
                    match item.as_str().and_then(VisionModelId::from_id) {
                        Some(m) => requested.push(m),
                        None => return err(400, &format!("Modelo de visão inválido: {}", js_string(item))),
                    }
                }
            }
            let image_url = input.get("imageUrl").and_then(|v| v.as_str());
            let prompt = input.get("prompt").and_then(|v| v.as_str());
            let signal = proxy.admin_signal.clone();
            match proxy.vision.benchmark(requested, image_url, prompt, &signal).await {
                Ok(results) => {
                    proxy.log_line_pub(
                        "info",
                        &format!("Teste de latência de visão concluído ({} modelos)", results.len()),
                        None,
                        None,
                    );
                    HttpResponse::json_value(
                        200,
                        &json!({"ok": true, "results": serde_json::to_value(&results).unwrap_or(Value::Null), "vision": serde_json::to_value(proxy.vision.snapshot()).unwrap_or(Value::Null)}),
                    )
                    .no_store()
                }
                Err(e) => err(e.status(), e.message()),
            }
        }
        "reset_metrics" => {
            proxy.vision.reset_metrics();
            proxy.log_line_pub("info", "Métricas de visão zeradas", None, None);
            HttpResponse::json_value(200, &json!({"ok": true, "vision": serde_json::to_value(proxy.vision.snapshot()).unwrap_or(Value::Null)})).no_store()
        }
        "reset_circuit" => {
            let mut model: Option<VisionModelId> = None;
            if let Some(m) = input.get("model") {
                if !m.is_null() {
                    match m.as_str().and_then(VisionModelId::from_id) {
                        Some(parsed) => model = Some(parsed),
                        None => return err(400, "Modelo de visão inválido."),
                    }
                }
            }
            proxy.vision.reset_circuit(model);
            proxy.log_line_pub("info", "Circuito de visão reaberto", None, None);
            HttpResponse::json_value(200, &json!({"ok": true, "vision": serde_json::to_value(proxy.vision.snapshot()).unwrap_or(Value::Null)})).no_store()
        }
        "clear_cache" => {
            proxy.vision.clear_cache();
            proxy.log_line_pub("info", "Cache de descrições de visão limpo", None, None);
            HttpResponse::json_value(200, &json!({"ok": true, "vision": serde_json::to_value(proxy.vision.snapshot()).unwrap_or(Value::Null)})).no_store()
        }
        "refresh_metadata" => {
            for model in ModelId::all() {
                proxy.lookup_model_metadata(model, true).await;
            }
            proxy.log_line_pub("info", "Detalhes dos modelos atualizados via NVIDIA", None, None);
            HttpResponse::json_value(200, &json!({"ok": true, "vision": serde_json::to_value(proxy.vision.snapshot()).unwrap_or(Value::Null)})).no_store()
        }
        _ => err(400, "Ação inválida."),
    }
}

pub fn valid_account_name(value: &Value) -> bool {
    let Some(s) = value.as_str() else { return false };
    // /^[a-z0-9][a-z0-9_-]{0,63}$/
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit() => {}
        _ => return false,
    }
    s.len() <= 64 && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

pub async fn handle_accounts_action(proxy: Arc<ProxyCore>, input: &Value) -> HttpResponse {
    let action = input.get("action").and_then(|a| a.as_str()).unwrap_or("");
    let id_value = input.get("id").cloned().unwrap_or(Value::Null);
    let name_value = input.get("name").cloned().unwrap_or(Value::Null);

    if action == "settings" {
        let settings_input = input.get("settings").cloned().unwrap_or(Value::Null);
        return save_settings_route(&proxy, &settings_input);
    }
    if action == "orchestrator" {
        let payload = input.get("payload").cloned().unwrap_or(Value::Null);
        if !payload.is_object() {
            return err(400, "Ação inválida.");
        }
        return handle_orchestrator_action(&proxy, &payload).await;
    }
    if action == "benchmarks" {
        let payload = input.get("payload").cloned().unwrap_or(Value::Null);
        if !payload.is_object() {
            return err(400, "Ação inválida.");
        }
        return handle_benchmarks_action(&proxy, &payload).await;
    }
    if action == "vision" {
        let payload = input.get("payload").cloned().unwrap_or(Value::Null);
        if !payload.is_object() {
            return err(400, "Ação inválida.");
        }
        return handle_vision_action(&proxy, &payload).await;
    }
    if action == "stop" {
        // Parar o processamento de um perfil: instantâneo, sem o lock de
        // gerenciamento (que outras operações podem estar segurando).
        if !valid_account_name(&id_value) {
            return err(400, "Informe uma conta válida.");
        }
        let id = id_value.as_str().unwrap_or("");
        return match proxy.stop_account(id) {
            Ok(result) => HttpResponse::json_value(200, &result).no_store(),
            Err(e) => err(404, &e),
        };
    }

    let id = id_value.as_str().unwrap_or("");
    let name = name_value.as_str().unwrap_or("");
    if !["add", "rename", "remove", "validate", "mascot", "sync"].contains(&action)
        || (action != "sync" && !valid_account_name(&id_value))
        || (action == "rename" && !valid_account_name(&name_value))
    {
        return err(400, "Informe uma conta válida.");
    }
    if *proxy.managing.lock().unwrap() {
        return err(409, "Aguarde a operação em andamento.");
    }
    *proxy.managing.lock().unwrap() = true;
    let result = handle_accounts_inner(proxy.clone(), action, id, name, input).await;
    *proxy.managing.lock().unwrap() = false;
    result
}

fn save_settings_route(proxy: &Arc<ProxyCore>, input: &Value) -> HttpResponse {
    let state = proxy.dashboard.as_ref().map(|d| d.state());
    let proxy2 = proxy.clone();
    let proxy3 = proxy.clone();
    proxy.settings.save(
        input,
        state.as_deref(),
        &move |changes| proxy2.apply_settings_map(changes),
        &move || {
            if let Some(hub) = proxy3.backend_hub() {
                hub.schedule_snapshot_push();
            }
        },
    )
}

async fn handle_accounts_inner(
    proxy: Arc<ProxyCore>,
    action: &str,
    id: &str,
    name: &str,
    input: &Value,
) -> HttpResponse {
    let dashboard = match &proxy.dashboard {
        Some(d) => d.clone(),
        None => return err(503, "Persistência indisponível."),
    };
    // posição real (mesma regra do TS: primeiro não removido com account === id)
    let index: Option<usize> = {
        let removed = proxy.removed.lock().unwrap().clone();
        let sources = proxy.sources.lock().unwrap();
        sources.iter().position(|s| {
            let pos = sources.iter().position(|x| std::ptr::eq(x, s)).unwrap_or(usize::MAX);
            !removed.contains(&pos) && s.account_name(pos) == id
        })
    };

    if action == "sync" {
        let inventory = (proxy.key_sources)().await;
        let plan = {
            let sources_snapshot: Vec<crate::proxy::types::ContextSource> = proxy
                .sources
                .lock()
                .unwrap()
                .iter()
                .map(|s| match s {
                    ProxySource::NvidiaApi(src) => crate::proxy::types::ContextSource::NvidiaApi(
                        crate::proxy::types::NvidiaApiSourceInfo {
                            account: src.account.clone(),
                            models: src.models.clone(),
                            fingerprint: Some(src.fingerprint().to_string()),
                        },
                    ),
                    ProxySource::Browser { account, .. } => crate::proxy::types::ContextSource::Browser {
                        account: account.clone(),
                    },
                })
                .collect();
            let fresh: Vec<crate::proxy::types::NvidiaApiSourceInfo> = inventory
                .sources
                .iter()
                .map(|src| crate::proxy::types::NvidiaApiSourceInfo {
                    account: src.account.clone(),
                    models: src.models.clone(),
                    fingerprint: Some(src.fingerprint().to_string()),
                })
                .collect();
            plan_key_sync(&sources_snapshot, &proxy.removed.lock().unwrap().clone(), &fresh, &inventory.names)
        };
        let fresh_by_account: std::collections::HashMap<String, Arc<NvidiaApiSource>> = inventory
            .sources
            .iter()
            .map(|s| (s.account.clone(), Arc::new(s.clone())))
            .collect();
        for (idx, info) in &plan.update {
            let fresh = fresh_by_account.get(&info.account).cloned();
            if let Some(fresh) = fresh {
                proxy.sources.lock().unwrap()[*idx] = ProxySource::NvidiaApi(fresh);
            }
            proxy.gate.reset_account(*idx);
        }
        for (idx, info) in &plan.resurrect {
            let previous_is_api = proxy.sources.lock().unwrap()[*idx].is_nvidia_api();
            let previous_fingerprint = match &proxy.sources.lock().unwrap()[*idx] {
                ProxySource::NvidiaApi(src) => Some(src.fingerprint().to_string()),
                _ => None,
            };
            if let Some(fresh) = fresh_by_account.get(&info.account).cloned() {
                proxy.sources.lock().unwrap()[*idx] = ProxySource::NvidiaApi(fresh);
            }
            if previous_is_api && previous_fingerprint.as_deref() != info.fingerprint.as_deref() {
                proxy.gate.reset_account(*idx);
            }
            proxy.removed.lock().unwrap().remove(idx);
            proxy.gate.pause(*idx, false);
        }
        for source in &plan.add {
            if let Some(fresh) = fresh_by_account.get(&source.account).cloned() {
                proxy.sources.lock().unwrap().push(ProxySource::NvidiaApi(fresh));
                proxy.browsers.lock().unwrap().push(None);
                proxy.gate.add(1);
            }
        }
        let mut removed_names: Vec<String> = Vec::new();
        let mut retiring: Vec<String> = Vec::new();
        for idx in &plan.retire {
            let account = proxy.sources.lock().unwrap()[*idx].account_name(*idx);
            if proxy.gate.retire(*idx) {
                proxy.removed.lock().unwrap().insert(*idx);
                removed_names.push(account);
            } else {
                retiring.push(account);
            }
        }
        for entry in &plan.update {
            proxy.log_line_pub("info", "Chave da API atualizada", Some(&entry.1.account), None);
        }
        for source in &plan.add {
            proxy.log_line_pub("info", "Chave da API adicionada", Some(&source.account), None);
        }
        for account_name in &removed_names {
            proxy.log_line_pub("info", "Chave da API removida", Some(account_name), None);
        }
        for account_name in &retiring {
            proxy.log_line_pub("info", "Chave da API sai do rodízio ao terminar", Some(account_name), None);
        }
        proxy.vision.notify();
        let added: Vec<String> = plan.add.iter().map(|s| s.account.clone()).collect();
        let updated: Vec<String> = plan.update.iter().map(|(_, s)| s.account.clone()).collect();
        return HttpResponse::json_value(
            200,
            &json!({"ok": true, "added": added, "updated": updated, "removed": removed_names, "retiring": retiring, "unchanged": plan.unchanged}),
        );
    }

    if action == "mascot" {
        if !dashboard.list_accounts().iter().any(|a| a == id) {
            return err(404, "Perfil não encontrado.");
        }
        let shape = input.get("shape").and_then(|v| v.as_str()).unwrap_or("");
        let color = input.get("color").and_then(|v| v.as_str()).unwrap_or("");
        if name.trim().is_empty() || name.chars().count() > 32 || !["orb", "cat", "robot"].contains(&shape) || !["mint", "blue", "peach", "lilac"].contains(&color) {
            return err(400, "Escolha nome, forma e cor do mascote.");
        }
        dashboard.state().mascot(id, name.trim(), shape, color);
        proxy.log_line_pub("info", "Mascote atualizado", Some(id), None);
        return HttpResponse::json_value(200, &json!({"ok": true}));
    }

    let mut paused = false;
    let mut closed = false;
    let index_usize = index;
    if let Some(idx) = index_usize {
        if ["add", "rename", "remove"].contains(&action) {
            if !proxy.gate.pause(idx, true) {
                return err(409, "A conta tem requisições ativas. Tente novamente quando estiver livre.");
            }
            paused = true;
            let lifecycle_opt = proxy.browsers.lock().unwrap()[idx].clone();
            if let Some(lifecycle) = lifecycle_opt {
                lifecycle.close().await;
            }
            closed = true;
        }
    }

    let perform_context = if action == "validate" {
        if let Some(idx) = index_usize {
            let lifecycle_opt = proxy.browsers.lock().unwrap()[idx].clone();
            match lifecycle_opt {
                Some(lifecycle) => lifecycle.get(&proxy.admin_signal).await.ok(),
                None => None,
            }
        } else {
            None
        }
    } else {
        None
    };

    let perform_result = dashboard
        .perform(action, id, if action == "rename" { Some(name) } else { None }, &proxy.admin_signal, perform_context)
        .await;

    let response = match perform_result {
        Ok(result) => {
            if action == "add" && index_usize.is_none() {
                let source = dashboard.source(id);
                let lifecycle = match &source {
                    ProxySource::Browser { lifecycle, .. } => Some(lifecycle.clone()),
                    _ => None,
                };
                proxy.sources.lock().unwrap().push(source);
                proxy.browsers.lock().unwrap().push(lifecycle);
                proxy.gate.add(0);
            } else if action == "rename" {
                if let Some(idx) = index_usize {
                    let replacement = dashboard.source(name);
                    let lifecycle = match &replacement {
                        ProxySource::Browser { lifecycle, .. } => Some(lifecycle.clone()),
                        _ => None,
                    };
                    proxy.sources.lock().unwrap()[idx] = replacement;
                    proxy.browsers.lock().unwrap()[idx] = lifecycle;
                }
                dashboard.state().rename(id, name);
            } else if action == "remove" {
                if let Some(idx) = index_usize {
                    proxy.removed.lock().unwrap().insert(idx);
                }
                dashboard.state().remove(id);
            }
            let log_message = match action {
                "add" => "Sessão reconhecida",
                "rename" => "Perfil renomeado",
                "remove" => "Perfil removido",
                "validate" => {
                    if result.get("authenticated") == Some(&Value::Bool(true)) {
                        "Sessão válida"
                    } else {
                        "Login necessário"
                    }
                }
                _ => "",
            };
            proxy.log_line_pub(
                "info",
                log_message,
                Some(if action == "rename" { name } else { id }),
                None,
            );
            proxy.vision.notify();
            HttpResponse::json_value(200, &result)
        }
        Err(e) => err(409, &e),
    };

    if paused {
        if let Some(idx) = index_usize {
            if !proxy.removed.lock().unwrap().contains(&idx) {
                let source_is_api = proxy.sources.lock().unwrap()[idx].is_nvidia_api();
                if closed && !source_is_api {
                    match &proxy.sources.lock().unwrap()[idx] {
                        ProxySource::Browser { lifecycle, .. } => {
                            proxy.browsers.lock().unwrap()[idx] = Some(lifecycle.clone());
                        }
                        _ => {}
                    }
                }
                proxy.gate.pause(idx, false);
            }
        }
    }
    response
}

pub fn handle_telemetry_post(proxy: &Arc<ProxyCore>, body: &Value) -> HttpResponse {
    let Some(state) = proxy.dashboard.as_ref().map(|d| d.state()) else {
        return HttpResponse::json_value(200, &json!({"ok": true, "accepted": 0}));
    };
    let events = body.get("events").and_then(|e| e.as_array()).cloned().unwrap_or_default();
    let mut accepted = 0usize;
    for event in events.iter().take(500) {
        let kind_s = event.get("kind").map(js_string).unwrap_or_default();
        let name = event.get("name").map(|v| match v {
            Value::String(s) => s.trim().to_string(),
            _ => String::new(),
        }).unwrap_or_default();
        let model = event.get("model").map(|v| match v {
            Value::String(s) => s.trim().to_string(),
            _ => String::new(),
        }).unwrap_or_default();
        let duration = event.get("duration_ms").and_then(|v| v.as_f64()).unwrap_or(f64::NAN);
        let tokens = event.get("tokens").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let kind = match kind_s.as_str() {
            "tool" => TelemetryItemKind::Tool,
            "mcp" => TelemetryItemKind::Mcp,
            "skill" => TelemetryItemKind::Skill,
            _ => continue,
        };
        if name.is_empty() || model.is_empty() || !duration.is_finite() || duration < 0.0 {
            continue;
        }
        let run = TelemetryRun {
            at: event.get("at").and_then(|v| v.as_str()).map(|s| s.to_string()),
            model,
            account: event.get("account").and_then(|v| v.as_str()).map(|s| s.to_string()),
            kind,
            name,
            duration_ms: duration as i64,
            tokens: if tokens.is_finite() && tokens > 0.0 { tokens as i64 } else { 0 },
            source: "cliente".to_string(),
            calls: Some(1),
        };
        state.record_run(&run);
        accepted += 1;
    }
    if let Some(hub) = proxy.backend_hub() {
        hub.schedule_snapshot_push();
    }
    HttpResponse::json_value(200, &json!({"ok": true, "accepted": accepted}))
}

#[allow(dead_code)]
fn _unused(_: BenchmarkResultRow) {
    let _ = fast_failover_policy();
    let _ = AbortSignal::new();
}

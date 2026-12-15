use ivvo_backend::dashboard_state::OrchestratorOutcomeRecord;
use ivvo_backend::models::ModelId;
use ivvo_backend::proxy::orchestrator::*;
use serde_json::json;
use std::sync::{Arc, Mutex};

fn outcome(model: ModelId, ok: bool, ttft: Option<f64>, duration: f64, tps: Option<f64>) -> OrchestratorOutcomeRecord {
    OrchestratorOutcomeRecord {
        at: None,
        model: model.as_str().to_string(),
        account: None,
        transport: None,
        source: "benchmark".into(),
        decision_reason: None,
        task_kind: None,
        ok,
        timed_out: Some(!ok && ttft.is_none()),
        failure_kind: if ok { None } else { Some("stall".into()) },
        ttft_ms: ttft,
        duration_ms: duration,
        output_tokens: None,
        tokens_per_sec: tps,
        failover_from: None,
    }
}

fn make(initial: serde_json::Value, now: Arc<Mutex<i64>>) -> Arc<Orchestrator> {
    let now2 = now.clone();
    Orchestrator::new(None, Some(&initial), Arc::new(move || *now2.lock().unwrap())).unwrap()
}

#[test]
fn escolhe_mais_rapido_com_alta_acertividade() {
    let now = Arc::new(Mutex::new(1_000_000i64));
    let orch = make(
        json!({"models": ["moonshotai/kimi-k3.1-pro", "minimaxai/minimax-m3.1-flash", "z-ai/glm-5.3-flash"], "exploreEvery": 0, "strategy": "balanced"}),
        now.clone(),
    );
    for _ in 0..4 {
        let t = {
            let mut n = now.lock().unwrap();
            *n += 1000;
            *n
        };
        let mut feed = |m: ModelId, ok: bool, ttft: Option<f64>, dur: f64, tps: Option<f64>| {
            let mut o = outcome(m, ok, ttft, dur, tps);
            o.timed_out = Some(!ok);
            orch.record_outcome_at(&o, t);
        };
        feed(ModelId::Minimax, true, Some(150.0), 350.0, Some(90.0));
        feed(ModelId::Kimi, true, Some(1200.0), 2500.0, Some(30.0));
        // glm: 60% falhas — emula o loop do TS (sucesso só no i=0 via contagem externa)
        let glm_ok = orch.snapshot(&ModelId::all(), &|_| true, false, t).models.iter().find(|m| m.model == ModelId::Glm).map(|m| m.samples).unwrap_or(0) == 0;
        feed(ModelId::Glm, glm_ok, if glm_ok { Some(80.0) } else { None }, if glm_ok { 180.0 } else { 25_000.0 }, None);
    }
    let t = *now.lock().unwrap();
    let plan = orch.plan(&ModelId::all(), &|_| true, t, None).unwrap();
    assert_eq!(plan.primary, ModelId::Minimax);
    assert_eq!(plan.candidates[0].model, ModelId::Minimax);
    assert_eq!(plan.candidates[1].model, ModelId::Kimi);
}

#[test]
fn janelas_padrao_120s() {
    let config = default_orchestrator_config();
    assert_eq!(config.response_timeout_ms, 120_000);
    assert_eq!(config.stall_timeout_ms, 120_000);
}

#[test]
fn classifica_tarefas_do_garcom() {
    let classify = |body: serde_json::Value, headers: &[(String, String)]| {
        classify_request_task(&body, headers, 48_000, true)
    };
    let r = classify(json!({"messages": [{"role": "user", "content": "/plan desenhe a arquitetura de cache"}]}), &[]);
    assert_eq!((r.task, r.reason.as_str(), r.has_images), (WaiterTaskKind::Planning, "slash_plan", false));
    let r = classify(json!({"messages": [{"role": "user", "content": "Explain how Rust ownership works"}]}), &[]);
    assert_eq!((r.task, r.reason.as_str()), (WaiterTaskKind::Planning, "planning_intent"));
    let r = classify(json!({"messages": [{"role": "user", "content": "Implementar endpoint POST /api/projects em src/http.ts"}]}), &[]);
    assert_eq!(r.task, WaiterTaskKind::Coding);
    assert!(!r.has_images);
    let r = classify(json!({"messages": [
        {"role": "assistant", "content": null, "tool_calls": [{"id": "t1", "function": {"name": "edit_file", "arguments": "{}"}}]},
        {"role": "tool", "tool_call_id": "t1", "content": "ok"},
        {"role": "user", "content": "Continue"}
    ]}), &[]);
    assert_eq!((r.task, r.reason.as_str()), (WaiterTaskKind::Coding, "recent_coding_tool"));
    let r = classify(json!({"messages": [
        {"role": "assistant", "content": null, "tool_calls": [{"id": "t1", "function": {"name": "run_command", "arguments": "{}"}}]},
        {"role": "tool", "tool_call_id": "t1", "content": "Error: cargo compilation failed with exit code 1"},
        {"role": "assistant", "content": "Failed again with TypeError in parser"},
        {"role": "user", "content": "try again"}
    ]}), &[]);
    assert_eq!((r.task, r.reason.as_str()), (WaiterTaskKind::Extreme, "error_retry_loop"));
    let r = classify(json!({"messages": [{"role": "user", "content": "Run a security audit and deep debugging on deadlock race condition"}]}), &[]);
    assert_eq!((r.task, r.reason.as_str()), (WaiterTaskKind::Extreme, "extreme_complexity"));
    let many: Vec<serde_json::Value> = (0..16)
        .map(|i| json!({"role": if i % 2 == 0 { "user" } else { "assistant" }, "content": format!("turn {i}")}))
        .collect();
    let r = classify(json!({"messages": many}), &[]);
    assert_eq!((r.task, r.reason.as_str()), (WaiterTaskKind::Extreme, "conversation_depth"));
    let r = classify(json!({"messages": [{"role": "user", "content": "x".repeat(49_000)}]}), &[]);
    assert_eq!((r.task, r.reason.as_str()), (WaiterTaskKind::Extreme, "context_chars"));
    let r = classify(json!({"messages": [{"role": "user", "content": [
        {"type": "text", "text": "Descreva a arquitetura desta tela"},
        {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}}
    ]}]}), &[]);
    assert_eq!((r.task, r.reason.as_str(), r.has_images), (WaiterTaskKind::Planning, "planning_intent", true));
    let r = classify(
        json!({"messages": [{"role": "user", "content": "oi"}]}),
        &[("X-Ivvo-Task-Kind".into(), "extreme".into())],
    );
    assert_eq!((r.task, r.reason.as_str()), (WaiterTaskKind::Extreme, "header:x-ivvo-task-kind"));
    let old = classify(json!({}), &[("x-novidia-task-kind".into(), "extreme".into())]);
    assert_eq!(old.task, WaiterTaskKind::Extreme);
}

#[test]
fn garcom_roteia_por_tier_e_prefere_minimax_com_imagem() {
    let now = Arc::new(Mutex::new(8_000_000i64));
    let orch = make(json!({"exploreEvery": 0, "circuitBreakerFailures": 2}), now.clone());
    let t = *now.lock().unwrap();
    let all = ModelId::all();
    let plan_planning = orch
        .plan(&all, &|_| true, t, Some(&PlanContext {
            body: Some(json!({"messages": [{"role": "user", "content": "Planeje a próxima sprint"}]})),
            ..Default::default()
        }))
        .unwrap();
    assert_eq!(plan_planning.task, Some(WaiterTaskKind::Planning));
    assert_eq!(plan_planning.primary, ModelId::Kimi);

    let plan_vision = orch
        .plan(&all, &|_| true, t, Some(&PlanContext {
            body: Some(json!({"messages": [{"role": "user", "content": [
                {"type": "text", "text": "Analise o diagrama"},
                {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}}
            ]}]})),
            ..Default::default()
        }))
        .unwrap();
    assert_eq!(plan_vision.task, Some(WaiterTaskKind::Planning));
    assert_eq!(plan_vision.has_images, Some(true));
    assert_eq!(plan_vision.primary, ModelId::Minimax);

    let plan_coding = orch
        .plan(&all, &|_| true, t, Some(&PlanContext {
            body: Some(json!({"messages": [{"role": "user", "content": "Corrigir bug em src/http.ts"}]})),
            ..Default::default()
        }))
        .unwrap();
    assert_eq!(plan_coding.task, Some(WaiterTaskKind::Coding));
    assert_eq!(plan_coding.primary, ModelId::Inkling);
    let rest: Vec<ModelId> = plan_coding.candidates.iter().skip(1).take(3).map(|c| c.model).collect();
    assert_eq!(rest, vec![ModelId::Glm, ModelId::Minimax, ModelId::Kimi]);

    let plan_extreme = orch
        .plan(&all, &|_| true, t, Some(&PlanContext {
            body: Some(json!({"messages": [{"role": "user", "content": "Security audit for multi-file architecture refactor"}]})),
            ..Default::default()
        }))
        .unwrap();
    assert_eq!(plan_extreme.task, Some(WaiterTaskKind::Extreme));
    assert_eq!(plan_extreme.primary, ModelId::Kimi);

    // abre circuito do inkling (2 falhas) -> coding cai para glm
    for _ in 0..2 {
        orch.record_outcome_at(&outcome(ModelId::Inkling, false, None, 400.0, None), t);
    }
    let fallback = orch
        .plan(&all, &|_| true, t, Some(&PlanContext {
            body: Some(json!({"messages": [{"role": "user", "content": "Implementar função foo()"}]})),
            ..Default::default()
        }))
        .unwrap();
    assert_eq!(fallback.task, Some(WaiterTaskKind::Coding));
    assert_eq!(fallback.primary, ModelId::Glm);
    assert_eq!(fallback.candidates[1].model, ModelId::Minimax);
    assert_eq!(fallback.candidates[2].model, ModelId::Kimi);

    // waiter desligado volta ao líder puro
    for model in ModelId::all() {
        orch.record_outcome_at(
            &outcome(model, true, Some(if model == ModelId::Minimax { 90.0 } else { 800.0 }), if model == ModelId::Minimax { 200.0 } else { 1500.0 }, None),
            t,
        );
    }
    orch.configure(&json!({"waiterEnabled": false})).unwrap();
    let disabled = orch
        .plan(&all, &|_| true, t, Some(&PlanContext {
            body: Some(json!({"messages": [{"role": "user", "content": "Implementar função foo()"}]})),
            ..Default::default()
        }))
        .unwrap();
    assert_eq!(disabled.task, None);
    assert_eq!(disabled.primary, ModelId::Minimax);
}

#[test]
fn circuito_abre_e_recupera() {
    let now = Arc::new(Mutex::new(2_000_000i64));
    let orch = make(json!({"circuitBreakerFailures": 2, "circuitBreakerCooldownMs": 60_000, "exploreEvery": 0}), now.clone());
    let t0 = *now.lock().unwrap();
    for _ in 0..2 {
        orch.record_outcome_at(&outcome(ModelId::Kimi, false, None, 400.0, None), t0);
    }
    let snap = orch.snapshot(&ModelId::all(), &|_| true, false, t0);
    let kimi = snap.models.iter().find(|m| m.model == ModelId::Kimi).unwrap();
    assert_eq!(kimi.circuit, "open");
    assert_eq!(kimi.consecutive_failures, 2);
    assert!(kimi.cooldown_remaining_ms > 0);
    // após cooldown: half-open; sucesso fecha
    let t1 = t0 + 60_001;
    let snap2 = orch.snapshot(&ModelId::all(), &|_| true, false, t1);
    assert_eq!(snap2.models.iter().find(|m| m.model == ModelId::Kimi).unwrap().circuit, "half-open");
    orch.record_outcome_at(&outcome(ModelId::Kimi, true, Some(200.0), 500.0, Some(50.0)), t1);
    let snap3 = orch.snapshot(&ModelId::all(), &|_| true, false, t1);
    assert_eq!(snap3.models.iter().find(|m| m.model == ModelId::Kimi).unwrap().circuit, "closed");
}

#[test]
fn validacao_de_config_mensagens_exatas() {
    let current = default_orchestrator_config();
    let err = validate_orchestrator_config(&json!({"responseTimeoutMs": 10}), &current).unwrap_err();
    assert_eq!(err, "Janela de resposta (ms) deve ser um inteiro entre 200 e 300000.");
    let err = validate_orchestrator_config(&json!({"models": ["foo"]}), &current).unwrap_err();
    assert_eq!(err, "Modelo desconhecido no orquestrador: foo.");
    let err = validate_orchestrator_config(&json!({"models": []}), &current).unwrap_err();
    assert_eq!(err, "A lista de modelos deve conter pelo menos um modelo.");
    let err = validate_orchestrator_config(&json!("não-objeto"), &current).unwrap_err();
    assert_eq!(err, "Configuração do orquestrador inválida.");
}

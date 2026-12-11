use novidia_backend_rust::dashboard_state::*;
use novidia_backend_rust::proxy::benchmarks::build_benchmark_snapshot;
use novidia_backend_rust::telemetry::*;
use serde_json::json;
use std::path::{Path, PathBuf};

fn state() -> DashboardState {
    open_dashboard_state(Path::new(":memory:"))
}

#[test]
fn telemetria_guarda_eventos_itens_e_execucoes() {
    let state = state();
    let model = "moonshotai/kimi-k3.1-pro";
    state.record_telemetry(
        &TelemetryEvent {
            at: None,
            model: model.into(),
            account: "teste".into(),
            transport: "playground".into(),
            duration_ms: 1200,
            measured: true,
            input_tokens: 100,
            output_tokens: 40,
            total_tokens: 140,
            prompt_tokens: 60,
            tool_tokens: 20,
            skill_tokens: 10,
            mcp_tokens: 10,
            declared_tools: 2,
            declared_mcps: 1,
            declared_skills: 1,
            tool_calls: 3,
            mcp_calls: 1,
            skill_calls: 0,
        },
        &[
            TelemetryItemInput { item: NamedItem { kind: NamedKind::Tool, name: "Read".into(), tokens: 20 }, calls: Some(3) },
            TelemetryItemInput { item: NamedItem { kind: NamedKind::Mcp, name: "playwright".into(), tokens: 10 }, calls: Some(1) },
            TelemetryItemInput { item: NamedItem { kind: NamedKind::Skill, name: "impeccable".into(), tokens: 10 }, calls: Some(0) },
        ],
    );
    state.record_run(&TelemetryRun {
        at: None,
        model: model.into(),
        account: Some("teste".into()),
        kind: ItemKind::Tool,
        name: "Read".into(),
        duration_ms: 850,
        tokens: 120,
        source: "observado".into(),
        calls: Some(0),
    });
    let snapshot = state.telemetry();
    assert_eq!(snapshot["totals"]["events"], json!(1));
    assert_eq!(snapshot["totals"]["input_tokens"], json!(100));
    assert_eq!(snapshot["totals"]["output_tokens"], json!(40));
    assert_eq!(snapshot["totals"]["total_tokens"], json!(140));
    assert_eq!(snapshot["models"][0]["model"], json!(model));
    assert_eq!(snapshot["models"][0]["tool_tokens"], json!(20));
    assert_eq!(snapshot["models"][0]["mcp_tokens"], json!(10));
    let items = snapshot["items"].as_array().unwrap();
    assert!(
        items.iter().any(|i| i["kind"] == json!("tool") && i["name"] == json!("Read") && i["calls"] == json!(3) && i["duration_ms"] == json!(850)),
        "items: {items:?}"
    );
    assert_eq!(snapshot["runs"][0]["duration_ms"], json!(850));
    assert_eq!(snapshot["runs"][0]["source"], json!("observado"));
    assert_eq!(snapshot["events"][0]["measured"], json!(1));
}

#[test]
fn settings_e_usage() {
    let state = state();
    assert!(state.settings().is_empty());
    let mut settings = DashboardSettings::new();
    settings.insert("deviceMask".into(), json!(true));
    settings.insert("queue".into(), json!(42));
    state.save_settings(&settings);
    assert_eq!(state.settings().get("deviceMask"), Some(&json!(true)));
    state.record("moonshotai/kimi-k3.1-pro", "default", Some(100), 500);
    state.record("moonshotai/kimi-k3.1-pro", "default", None, 200);
    let usage = state.usage();
    assert_eq!(usage.len(), 1);
    assert_eq!(usage[0]["account"], json!("default"));
    assert_eq!(usage[0]["calls"], json!(2));
    assert_eq!(usage[0]["tokens"], json!(100));
    assert_eq!(usage[0]["measured"], json!(1));
    assert_eq!(usage[0]["longest"], json!(500));
    // rename funde contas
    state.mascot("default", "Bot", "round", "red");
    state.rename("default", "equipe-b");
    assert_eq!(state.mascots()[0]["id"], json!("equipe-b"));
    state.remove("equipe-b");
    assert!(state.mascots().is_empty());
}

#[test]
fn timings_alimentam_benchmarks() {
    let state = state();
    state.record_timing(&RequestTimingRecord {
        at: Some("2026-01-02T00:00:00.000Z".into()),
        source: "direct".into(),
        model: "moonshotai/kimi-k3.1-pro".into(),
        account: Some("default".into()),
        transport: "playground".into(),
        page_mode: Some("warm".into()),
        ok: true,
        failure_kind: None,
        http_status: Some(200.0),
        queue_ms: Some(10.4),
        page_prep_ms: Some(20.0),
        submit_ms: None,
        dispatch_ms: None,
        upstream_wait_ms: None,
        stream_ms: Some(60.0),
        first_byte_ms: Some(70.0),
        total_ms: 1000.0,
        output_tokens: Some(100.0),
        tokens_per_sec: Some(100.0),
    });
    let rows = state.timings(10);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].queue_ms, Some(10.0)); // msInt arredonda
    assert_eq!(rows[0].day, "2026-01-02");
    let snap = build_benchmark_snapshot(&rows, &Default::default());
    assert_eq!(snap.summary.samples, 1);
    assert_eq!(snap.summary.avg_total_ms, Some(1000));
    state.reset_timings();
    assert!(state.timings(10).is_empty());
}

#[test]
fn outcomes_orquestrador_e_visao() {
    let state = state();
    state.record_orchestrator_outcome(&OrchestratorOutcomeRecord {
        at: Some("2026-01-01T00:00:00.000Z".into()),
        model: "moonshotai/kimi-k3.1-pro".into(),
        account: Some("default".into()),
        transport: Some("playground".into()),
        source: "orchestrator".into(),
        decision_reason: Some("direct".into()),
        task_kind: Some("chat".into()),
        ok: true,
        timed_out: None,
        failure_kind: None,
        ttft_ms: Some(123.6),
        duration_ms: 456.0,
        output_tokens: Some(10.0),
        tokens_per_sec: Some(12.5),
        failover_from: None,
    });
    let rows = state.orchestrator_outcomes(10);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].ttft_ms, Some(124));
    assert_eq!(rows[0].task_kind.as_deref(), Some("chat"));
    assert_eq!(rows[0].tokens_per_sec, Some(12.5));
    state.save_orchestrator_config(&json!({"mode": "balanced"}));
    assert_eq!(state.orchestrator_config(), Some(json!({"mode": "balanced"})));
    state.reset_orchestrator_outcomes();
    assert!(state.orchestrator_outcomes(10).is_empty());

    state.record_vision_outcome(&VisionOutcomeRecord {
        at: None,
        vision_model: "google/paligemma".into(),
        target_model: Some("moonshotai/kimi-k3.1-pro".into()),
        account: None,
        transport: None,
        source: "bridge".into(),
        decision_reason: None,
        ok: false,
        timed_out: Some(true),
        cache_hit: None,
        failure_kind: Some("stall".into()),
        ttft_ms: None,
        duration_ms: 9000.0,
        image_bytes: Some(1024.0),
        output_chars: None,
        failover_from: None,
    });
    let vrows = state.vision_outcomes(10);
    assert_eq!(vrows.len(), 1);
    assert_eq!(vrows[0].timed_out, 1);
    assert_eq!(vrows[0].image_bytes, Some(1024));
    state.save_vision_config(&json!({"enabled": true}));
    assert_eq!(state.vision_config(), Some(json!({"enabled": true})));
}

#[test]
fn projetos_upsert_touch_remove() {
    let state = state();
    let dir = std::env::temp_dir().join("novidia-proj-test");
    let path = dir.to_string_lossy().into_owned();
    let created = state.upsert_project(None, &path).unwrap();
    assert_eq!(created.name, "novidia-proj-test");
    assert_eq!(created.path, lexical_resolve(&path).to_string_lossy());
    assert_eq!(created.id.len(), 36);
    let again = state.upsert_project(Some("Meu Projeto"), &format!("{path}/"));
    // resolve remove a barra final: mesmo registro atualizado
    let again = again.unwrap();
    assert_eq!(again.id, created.id);
    assert_eq!(again.name, "Meu Projeto");
    let list = state.list_projects();
    assert_eq!(list.len(), 1);
    let touched = state.touch_project(&created.id).unwrap();
    assert!(touched.last_opened_at >= created.last_opened_at);
    assert!(state.remove_project(&created.id));
    assert!(!state.remove_project(&created.id));
    assert!(state.touch_project(&created.id).is_none());
    let err = state.upsert_project(None, "   ").unwrap_err();
    assert_eq!(err, "Caminho do projeto obrigatório.");
}

#[test]
fn load_settings_de_banco_inexistente_e_vazio() {
    let path = PathBuf::from("/tmp/novidia-nao-existe-xyz/dashboard.sqlite");
    assert!(load_dashboard_settings(&path).is_empty());
}

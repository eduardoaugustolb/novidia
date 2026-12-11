use novidia_backend_rust::proxy::live_chats::*;
use serde_json::json;
use std::sync::{Arc, Mutex};

fn store(now_start: i64) -> (LiveChatStore, Arc<Mutex<i64>>) {
    let now = Arc::new(Mutex::new(now_start));
    let now2 = now.clone();
    let store = LiveChatStore::with_options(
        Box::new(move || *now2.lock().unwrap()),
        30,
        Box::new(|| "abcd1234".to_string()),
    );
    (store, now)
}

fn start_input() -> StartInput {
    StartInput {
        account: "default".into(),
        transport: LiveChatTransport::Playground,
        model: "moonshotai/kimi-k3.1-pro".into(),
        messages: json!([
            {"role": "system", "content": "Seja breve."},
            {"role": "user", "content": "Oi!"}
        ]),
    }
}

#[test]
fn ciclo_de_vida_completo_e_snapshot() {
    let (store, now) = store(1_000);
    let id = store.start(start_input());
    assert_eq!(id, "chat_1_abcd1234");
    let snap = store.get(&id).unwrap();
    assert_eq!(snap.status, LiveChatStatus::Running);
    assert_eq!(snap.messages.len(), 2);
    assert_eq!(snap.started_at, "1970-01-01T00:00:01.000Z");
    assert_eq!(snap.duration_ms, 0);

    let events: Arc<Mutex<Vec<LiveChatStreamEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let ev2 = events.clone();
    let (sub_snap, sub_id) = store
        .subscribe(&id, Box::new(move |e| ev2.lock().unwrap().push(e)))
        .unwrap();
    assert_eq!(sub_snap.id, id);

    *now.lock().unwrap() = 1_500;
    store.push_event(&id, &json!({"choices": [{"delta": {"reasoning_content": "pensando "}}]}));
    store.push_event(&id, &json!({"choices": [{"delta": {"content": "olá ", "tool_calls": [{"index": 0, "id": "tc1", "function": {"name": "read", "arguments": "{\"a\":"}}]}}]}));
    store.push_event(&id, &json!({"choices": [{"finish_reason": "tool_calls", "delta": {"tool_calls": [{"index": 0, "function": {"arguments": "1}"}}]}}], "usage": {"prompt_tokens": 12}}));

    let snap = store.get(&id).unwrap();
    assert_eq!(snap.assistant.content, "olá ");
    assert_eq!(snap.assistant.reasoning, "pensando ");
    assert_eq!(snap.assistant.tool_calls.len(), 1);
    assert_eq!(snap.assistant.tool_calls[0].name, "read");
    assert_eq!(snap.assistant.tool_calls[0].arguments, "{\"a\":1}");
    assert_eq!(snap.assistant.tool_calls[0].id.as_deref(), Some("tc1"));
    assert_eq!(snap.finish_reason.as_deref(), Some("tool_calls"));
    assert_eq!(snap.duration_ms, 500);

    let activity = store.account_activity("default");
    assert_eq!(activity.current_model.as_deref(), Some("moonshotai/kimi-k3.1-pro"));
    assert_eq!(activity.active_chat_id.as_deref(), Some(id.as_str()));
    assert!(activity.active_chat_has_output);

    *now.lock().unwrap() = 2_000;
    store.finish(&id, LiveChatStatus::Completed, &FinishDetails::default());
    let snap = store.get(&id).unwrap();
    assert_eq!(snap.status, LiveChatStatus::Completed);
    assert_eq!(snap.duration_ms, 1_000);
    assert_eq!(snap.finished_at.as_deref(), Some("1970-01-01T00:00:02.000Z"));

    let events = events.lock().unwrap();
    assert!(matches!(events.last(), Some(LiveChatStreamEvent::Done { .. })));
    let deltas: Vec<String> = events
        .iter()
        .filter_map(|e| match e {
            LiveChatStreamEvent::Delta(d) => Some(d.to_json().to_string()),
            _ => None,
        })
        .collect();
    assert!(deltas.iter().any(|d| d.contains("\"content_delta\":\"olá \"")));
    assert!(deltas.iter().any(|d| d.contains("\"name_delta\":\"read\"")));
    store.unsubscribe(&id, sub_id);
}

#[test]
fn switch_account_reseta_assistente_e_emite_reset() {
    let (store, _now) = store(0);
    let id = store.start(start_input());
    let events: Arc<Mutex<Vec<LiveChatStreamEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let ev2 = events.clone();
    let _ = store.subscribe(&id, Box::new(move |e| ev2.lock().unwrap().push(e))).unwrap();
    store.push_event(&id, &json!({"choices": [{"delta": {"content": "x"}}]}));
    store.switch_account(&id, "equipe-b", LiveChatTransport::NvidiaApi);
    let snap = store.get(&id).unwrap();
    assert_eq!(snap.account, "equipe-b");
    assert_eq!(snap.transport, LiveChatTransport::NvidiaApi);
    assert_eq!(snap.assistant.content, "");
    assert!(events.lock().unwrap().iter().any(|e| matches!(e, LiveChatStreamEvent::Reset { .. })));
    // atividade saiu de default e foi para equipe-b
    assert_eq!(store.account_activity("default").active_chat_id, None);
    assert_eq!(store.account_activity("equipe-b").active_chat_id.as_deref(), Some(id.as_str()));
    store.reset_assistant(&id);
    assert!(events.lock().unwrap().iter().filter(|e| matches!(e, LiveChatStreamEvent::Reset { .. })).count() >= 2);
}

#[test]
fn sanitiza_mensagens_com_caps() {
    let long = "a".repeat(30_000);
    let msgs = sanitize_messages(&json!([
        {"role": "user", "content": long},
        "lixo",
        {"content": [{"type": "text", "text": "parte"}, {"type": "image_url", "image_url": {"url": "x"}}], "tool_calls": [{"id": "c1", "function": {"name": "f", "arguments": "{}"}}]}
    ]));
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].content.len(), 24_000);
    assert_eq!(msgs[0].truncated, Some(true));
    assert_eq!(msgs[0].original_length, Some(30_000));
    assert_eq!(msgs[1].role, "user");
    assert_eq!(msgs[1].content, "parte");
    assert_eq!(msgs[1].tool_calls.as_ref().unwrap()[0].name, "f");
}

#[test]
fn poda_por_ttl_e_por_quantidade() {
    let (store, now) = store(0);
    let ids: Vec<String> = (0..3)
        .map(|_| {
            let id = store.start(start_input());
            store.finish(&id, LiveChatStatus::Completed, &FinishDetails::default());
            id
        })
        .collect();
    // avança além do TTL e inicia outro chat (start chama prune)
    *now.lock().unwrap() = CHAT_TTL_MS + 1;
    let fresh = store.start(start_input());
    for id in &ids {
        assert!(store.get(id).is_none(), "chat antigo deveria ter sido podado: {id}");
    }
    assert!(store.get(&fresh).is_some());
}

#[test]
fn eventos_delta_nao_acontecem_apos_fim() {
    let (store, _now) = store(0);
    let id = store.start(start_input());
    store.finish(&id, LiveChatStatus::Failed, &FinishDetails { error: Some("boom".into()), ..Default::default() });
    store.push_event(&id, &json!({"choices": [{"delta": {"content": "tarde"}}]}));
    let snap = store.get(&id).unwrap();
    assert_eq!(snap.assistant.content, "");
    assert_eq!(snap.error.as_deref(), Some("boom"));
    // subscribe em chat concluido não adiciona ouvinte, mas devolve snapshot
    let (snap2, _sub) = store.subscribe(&id, Box::new(|_| {})).unwrap();
    assert_eq!(snap2.status, LiveChatStatus::Failed);
    assert!(store.get("inexistente").is_none());
    assert!(store.subscribe("inexistente", Box::new(|_| {})).is_none());
}

use novidia_backend_rust::models::ModelId;
use novidia_backend_rust::proxy::protocol::*;
use serde_json::json;
use std::sync::{Arc, Mutex};

#[test]
fn openai_request_traduz_reasoning() {
    assert_eq!(
        openai_request(&json!({"model": "m", "reasoning": {"effort": "high"}, "messages": []})).unwrap(),
        json!({"model": "m", "messages": [], "reasoning_effort": "high"})
    );
    assert_eq!(
        openai_request(&json!({"model": "z-ai/glm-5.3-flash", "reasoning": {"effort": "max"}})).unwrap(),
        json!({"model": "z-ai/glm-5.3-flash", "reasoning_effort": "max"})
    );
    assert_eq!(
        openai_request(&json!({"model": "m", "reasoning": {"enabled": false}})).unwrap(),
        json!({"model": "m", "reasoning_effort": "none"})
    );
    assert_eq!(
        openai_request(&json!({"model": "m", "reasoning_effort": "low", "reasoning": {"effort": "high"}})).unwrap(),
        json!({"model": "m", "reasoning_effort": "low"})
    );
    let err = openai_request(&json!({"reasoning": {"effort": "ultra"}})).unwrap_err();
    assert_eq!(err, "reasoning.effort deve ser none, low, medium ou high.");
}

#[test]
fn claude_request_traduz_mensagens_e_ferramentas() {
    let out = claude_request(&json!({
        "model": "moonshotai/kimi-k3.1-pro", "max_tokens": 100, "temperature": 0.5, "system": "sys",
        "messages": [
            {"role": "user", "content": "oi"},
            {"role": "assistant", "content": [{"type": "text", "text": "olá"}, {"type": "tool_use", "id": "t1", "name": "Read", "input": {"path": "x"}}]},
            {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t1", "content": "resultado"}]},
            {"role": "user", "content": [{"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAA"}}]}
        ],
        "tools": [{"name": "Read", "description": "lê", "input_schema": {"type": "object"}}],
        "tool_choice": {"type": "tool", "name": "Read", "disable_parallel_tool_use": true},
        "stop_sequences": ["STOP"]
    }))
    .unwrap();
    let expected = json!({
        "model": "moonshotai/kimi-k3.1-pro", "max_tokens": 100, "temperature": 0.5, "stop": ["STOP"],
        "messages": [
            {"role": "system", "content": "sys"},
            {"role": "user", "content": "oi"},
            {"role": "assistant", "content": "olá", "tool_calls": [{"id": "t1", "type": "function", "function": {"name": "Read", "arguments": "{\"path\":\"x\"}"}}]},
            {"role": "tool", "tool_call_id": "t1", "content": "resultado"},
            {"role": "user", "content": [{"type": "image_url", "image_url": {"url": "data:image/png;base64,AAA"}}]}
        ],
        "tools": [{"type": "function", "function": {"name": "Read", "description": "lê", "parameters": {"type": "object"}}}],
        "tool_choice": {"type": "function", "function": {"name": "Read"}},
        "parallel_tool_calls": false
    });
    assert_eq!(out, expected);
    // ordem de chaves igual ao TS (JSON.stringify nao emite undefined):
    let keys: Vec<String> = out.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        vec!["model", "max_tokens", "temperature", "stop", "messages", "tools", "tool_choice", "parallel_tool_calls"]
            .iter().map(|s| s.to_string()).collect::<Vec<String>>(),
        "ordem TS: model,max_tokens,temperature,top_p,stream,stop,messages (omitidos quando ausentes)"
    );
}

#[test]
fn completion_acumula_chunks_como_o_ts() {
    let mut c = Completion::default();
    c.apply(&json!({"id": "x", "created": 1, "model": "m", "choices": [{"index": 0, "delta": {"content": "Hel", "tool_calls": [{"index": 0, "id": "t1", "function": {"name": "Re", "arguments": ""}}]}}]}));
    c.apply(&json!({"choices": [{"index": 0, "delta": {"content": "lo", "tool_calls": [{"index": 0, "function": {"arguments": "{\"a\":1}"}}]}, "finish_reason": "tool_calls"}], "usage": {"prompt_tokens": 5, "completion_tokens": 3}}));
    assert!(c.complete());
    assert_eq!(
        c.result(),
        json!({
            "object": "chat.completion", "id": "x", "created": 1, "model": "m",
            "choices": [{"index": 0, "finish_reason": "tool_calls", "message": {"role": "assistant", "content": "Hello", "tool_calls": [{"type": "function", "function": {"name": "Re", "arguments": "{\"a\":1}"}, "id": "t1"}]}}],
            "usage": {"prompt_tokens": 5, "completion_tokens": 3}
        })
    );
    // ordem das chaves do tool_call: type,function,id (id entra depois, como no TS)
    let tool = &c.result()["choices"][0]["message"]["tool_calls"][0];
    let keys: Vec<&str> = tool.as_object().unwrap().keys().map(|s| s.as_str()).collect();
    assert_eq!(keys, vec!["type", "function", "id"]);
}

#[test]
fn claude_message_e_usage_separam_cache() {
    assert_eq!(
        claude_usage(Some(&json!({"prompt_tokens": 100, "completion_tokens": 20, "prompt_tokens_details": {"cached_tokens": 30}}))),
        json!({"input_tokens": 70, "cache_read_input_tokens": 30, "cache_creation_input_tokens": 0, "output_tokens": 20})
    );
    let msg = claude_message(
        &json!({"id": "chatcmpl-1", "choices": [{"finish_reason": "tool_calls", "message": {"content": "ok", "tool_calls": [{"id": "t1", "function": {"name": "Read", "arguments": "{\"path\":\"x\"}"}}]}}], "usage": {"prompt_tokens": 100, "completion_tokens": 20, "prompt_tokens_details": {"cached_tokens": 30}}}),
        ModelId::Kimi,
        || "unused-uuid".to_string(),
    )
    .unwrap();
    assert_eq!(msg["stop_reason"], json!("tool_use"));
    assert_eq!(msg["content"][1]["input"], json!({"path": "x"}));
    assert_eq!(msg["usage"]["input_tokens"], json!(70));
}

#[test]
fn claude_stream_emite_eventos_como_o_ts() {
    let events: Arc<Mutex<Vec<(String, serde_json::Value)>>> = Arc::new(Mutex::new(vec![]));
    let sink = {
        let events = events.clone();
        move |t: &str, d: serde_json::Value| events.lock().unwrap().push((t.to_string(), d))
    };
    let mut s = ClaudeStream::new(ModelId::Kimi, Box::new(sink));
    s.chunk(&json!({"id": "m1", "choices": [{"delta": {"content": "Hel"}}]}));
    s.chunk(&json!({"id": "m1", "choices": [{"delta": {"content": "lo"}}]}));
    let finish = claude_message(
        &json!({"id": "m1", "choices": [{"finish_reason": "stop", "message": {"content": "Hello"}}], "usage": {"prompt_tokens": 10, "completion_tokens": 2}}),
        ModelId::Kimi,
        || "unused".into(),
    )
    .unwrap();
    s.finish(&finish);
    let got = events.lock().unwrap();
    let types: Vec<&str> = got.iter().map(|(t, _)| t.as_str()).collect();
    assert_eq!(
        types,
        vec!["message_start", "content_block_start", "content_block_delta", "content_block_delta", "content_block_stop", "message_delta", "message_stop"]
    );
    assert_eq!(got[2].1["delta"]["text"], json!("Hel"));
    assert_eq!(got[5].1["delta"]["stop_reason"], json!("end_turn"));
    assert_eq!(got[5].1["usage"]["input_tokens"], json!(10));
}

#[test]
fn error_frame_e_headers_de_stream() {
    let f = error_frame(false, 429, "lento");
    assert_eq!(f, "data: {\"error\":{\"type\":\"rate_limit_error\",\"message\":\"lento\"}}\n\ndata: [DONE]\n\n");
    let fc = error_frame(true, 503, "fora");
    assert_eq!(fc, "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"fora\"}}\n\n");
    assert_eq!(normalize_status(529), 503);
    assert_eq!(normalize_status(499), 499);
    assert_eq!(normalize_status(200), 502);
    assert_eq!(normalize_status(404), 404);
    let (status, body) = error_response_body(true, 529, "x");
    assert_eq!(status, 503);
    assert_eq!(body, json!({"type": "error", "error": {"type": "overloaded_error", "message": "x"}}));
    assert_eq!(stream_headers(), vec![
        ("content-type".to_string(), "text/event-stream".to_string()),
        ("cache-control".to_string(), "no-cache".to_string()),
        ("x-accel-buffering".to_string(), "no".to_string()),
    ]);
}

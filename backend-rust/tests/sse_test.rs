use novidia_backend_rust::proxy::sse::SseParser;
use serde_json::json;

#[test]
fn parseia_eventos_e_done_e_ignora_fragmentos() {
    let mut p = SseParser::default();
    let ev = p.push("data: {\"a\":1}\n\ndata: incompleto\n\ndata: {\"b\":2}\r\n\r\n");
    assert_eq!(ev, vec![json!({"a": 1}), json!({"b": 2})]);
    assert!(!p.done());
    let ev = p.push("data: [DONE]\n\ndata: {\"c\":3}\n\n");
    assert!(ev.is_empty());
    assert!(p.done());
}

#[test]
fn guarda_buffer_parcial_entre_pushes() {
    let mut p = SseParser::default();
    assert!(p.push("data: {\"x\"").is_empty());
    let ev = p.push(":1}\n\n");
    assert_eq!(ev, vec![json!({"x": 1})]);
}

#[test]
fn ignora_linhas_sem_data_e_data_vazio() {
    let mut p = SseParser::default();
    let ev = p.push("event: ping\ndata:\n\ndata:   \n\n");
    assert!(ev.is_empty());
    assert!(!p.done());
}

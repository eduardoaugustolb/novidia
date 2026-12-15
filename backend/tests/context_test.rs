use ivvo_backend::proxy::context::*;
use serde_json::{Value, json};

fn msgs(v: Value) -> Vec<Value> {
    v.as_array().unwrap().clone()
}

#[test]
fn sanitiza_tool_orfa_e_ids_numericos() {
    let input = msgs(json!([
        {"role": "user", "content": "a"},
        {"role": "tool", "tool_call_id": "c1", "content": "saída da ferramenta"}
    ]));
    assert_eq!(
        sanitize_tool_messages(&input),
        msgs(json!([
            {"role": "user", "content": "a"},
            {"role": "user", "content": "[Resultado de ferramenta]\nsaída da ferramenta"}
        ]))
    );

    let input = msgs(json!([
        {"role": "user", "content": "a"},
        {"role": "assistant", "tool_calls": [{"id": 7, "type": "function", "function": {"name": "t", "arguments": "{}"}}]},
        {"role": "tool", "tool_call_id": 7, "content": "resultado"}
    ]));
    let out = sanitize_tool_messages(&input);
    assert_eq!(out[1]["tool_calls"][0]["id"], json!("7"));
    assert_eq!(out[2]["tool_call_id"], json!("7"));

    let image = json!({"type": "image_url", "image_url": {"url": "https://example.com/a.png"}});
    let input = msgs(json!([
        {"role": "user", "content": "a"},
        {"role": "tool", "tool_call_id": "compactada", "content": [{"type": "text", "text": "captura"}, image.clone()]}
    ]));
    assert_eq!(
        sanitize_tool_messages(&input)[1],
        json!({"role": "user", "content": [{"type": "text", "text": "[Resultado de ferramenta]"}, {"type": "text", "text": "captura"}, image]})
    );

    let ok = msgs(json!([
        {"role": "user", "content": "a"},
        {"role": "assistant", "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "t", "arguments": "{}"}}]},
        {"role": "tool", "tool_call_id": "c1", "content": "ok"}
    ]));
    assert_eq!(sanitize_tool_messages(&ok), ok);
}

#[test]
fn abaixo_do_soft_nao_toca_nada() {
    let messages = msgs(json!([
        {"role": "system", "content": "Você é um assistente."},
        {"role": "user", "content": "olá"},
        {"role": "assistant", "content": "oi"}
    ]));
    let report = optimize_context_messages(
        &messages,
        &OptimizeOptions {
            policy: Some(ContextPolicy {
                soft_budget_tokens: 1000,
                hard_budget_tokens: 2000,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    assert!(!report.compacted);
    assert_eq!(report.stage, OptimizationStage::None);
    assert_eq!(report.messages, messages);
}

#[test]
fn masking_preserva_recentes_e_spill() {
    let big = "linha de código\n".repeat(200);
    let messages = msgs(json!([
        {"role": "system", "content": "sys"},
        {"role": "user", "content": "edite o projeto"},
        {"role": "assistant", "content": "", "tool_calls": [{"id": "1", "type": "function", "function": {"name": "read_file", "arguments": "{}"}}]},
        {"role": "tool", "tool_call_id": "1", "content": big.clone()},
        {"role": "assistant", "content": "", "tool_calls": [{"id": "2", "type": "function", "function": {"name": "read_file", "arguments": "{}"}}]},
        {"role": "tool", "tool_call_id": "2", "content": format!("... [output spilled: 9000 bytes saved to /tmp/output.txt] ...\n{big}")},
        {"role": "assistant", "content": "", "tool_calls": [{"id": "3", "type": "function", "function": {"name": "read_file", "arguments": "{}"}}]},
        {"role": "tool", "tool_call_id": "3", "content": "resultado recente intacto"}
    ]));
    let report = optimize_context_messages(
        &messages,
        &OptimizeOptions {
            policy: Some(ContextPolicy {
                soft_budget_tokens: 100,
                hard_budget_tokens: 50_000,
                keep_recent_tool_results: 1,
                min_mask_chars: 100,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    assert!(report.compacted);
    assert_eq!(report.stage, OptimizationStage::ObservationMasking);
    assert_eq!(report.masked_observations, 2);
    assert!(
        report.messages[3]["content"]
            .as_str()
            .unwrap()
            .contains("Observação anterior omitida")
    );
    assert_eq!(
        report.messages[5]["content"],
        json!("... [output spilled: 9000 bytes saved to /tmp/output.txt] ...")
    );
    assert_eq!(
        report.messages[7]["content"],
        json!("resultado recente intacto")
    );
    assert!(report.tokens_after < report.tokens_before);
}

#[test]
fn omite_imagens_antigas() {
    let img = |u: &str| json!({"type": "image_url", "image_url": {"url": u}});
    let messages = msgs(json!([
        {"role": "user", "content": [img("data:image/png;base64,AAA"), {"type": "text", "text": "img1"}]},
        {"role": "assistant", "content": "ok 1"},
        {"role": "user", "content": [img("data:image/png;base64,BBB"), {"type": "text", "text": "img2"}]},
        {"role": "assistant", "content": "ok 2"},
        {"role": "user", "content": [img("data:image/png;base64,CCC"), {"type": "text", "text": "img3"}]}
    ]));
    let report = optimize_context_messages(
        &messages,
        &OptimizeOptions {
            policy: Some(ContextPolicy {
                soft_budget_tokens: 10,
                hard_budget_tokens: 50_000,
                max_recent_images: 1,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    assert!(report.compacted);
    assert_eq!(report.omitted_images, 2);
    assert_eq!(report.messages[0]["content"][0]["type"], json!("text"));
    assert_eq!(report.messages[2]["content"][0]["type"], json!("text"));
    assert_eq!(report.messages[4]["content"][0]["type"], json!("image_url"));
}

#[test]
fn janela_deslizante_sem_tool_orfa_na_cauda() {
    let messages = msgs(json!([
        {"role": "system", "content": "sys"},
        {"role": "user", "content": "objetivo inicial"},
        {"role": "assistant", "content": format!("passo 1 {}", "a".repeat(400))},
        {"role": "user", "content": format!("continue 1 {}", "b".repeat(400))},
        {"role": "assistant", "content": "", "tool_calls": [{"id": "t1", "type": "function", "function": {"name": "read", "arguments": "{}"}}]},
        {"role": "tool", "tool_call_id": "t1", "content": "ok"}
    ]));
    let report = optimize_context_messages(
        &messages,
        &OptimizeOptions {
            policy: Some(ContextPolicy {
                soft_budget_tokens: 50,
                hard_budget_tokens: 150,
                keep_recent_tool_results: 1,
                keep_recent_messages: 1,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    assert!(report.compacted);
    assert_eq!(report.stage, OptimizationStage::SlidingWindow);
    let tool_idx = report
        .messages
        .iter()
        .position(|m| m["role"] == json!("tool"))
        .unwrap();
    assert!(tool_idx > 0);
    assert_eq!(report.messages[tool_idx - 1]["role"], json!("assistant"));
}

#[test]
fn policy_reserva_saida() {
    assert_eq!(
        policy_for_model(Some(200_000), Some(8_000)).hard_budget_tokens,
        192_000
    );
    assert_eq!(policy_for_model(None, None), ContextPolicy::default());
    assert_eq!(
        policy_for_model(Some(40_000), Some(8_000)).hard_budget_tokens,
        32_000
    );
    // Soft escala com a janela (reserva de 15%), não trava nos 32k default.
    assert_eq!(
        policy_for_model(Some(200_000), Some(8_000)).soft_budget_tokens,
        170_000
    );
    assert_eq!(
        policy_for_model(Some(128_000), None).soft_budget_tokens,
        108_800
    );
}

//! Testes da poda de resultados de ferramentas.

use novidia_compaction::{
    ContextItem, ContextItemKind, PRUNE_MARKER, PruneConfigError, ToolResultPruneConfig,
    ToolResultPruner,
};
use serde_json::json;

fn tool_item(content: &str) -> ContextItem {
    ContextItem::new(ContextItemKind::Tool, content).with_label("tool:bash")
}

#[test]
fn poda_resultado_grande_preservando_extremos_e_relatando_bytes() {
    let pruner = ToolResultPruner::new(ToolResultPruneConfig {
        threshold_chars: 50,
        head_chars: 4,
        tail_chars: 3,
        keep_recent_results: 0,
    })
    .expect("configuração válida");

    let mut items = vec![tool_item(&"x".repeat(100))];
    let report = pruner.prune(&mut items);

    assert_eq!(report.pruned.len(), 1);
    let entry = &report.pruned[0];
    assert_eq!(entry.index, 0);
    assert_eq!(entry.label.as_deref(), Some("tool:bash"));
    assert_eq!(entry.chars_before, 100);
    assert!(entry.chars_after <= 50);
    assert_eq!(report.chars_saved, entry.chars_before - entry.chars_after);
    assert_eq!(report.bytes_saved, entry.bytes_saved);

    let expected = format!("{}{}{}", "x".repeat(4), PRUNE_MARKER, "xxx");
    assert_eq!(items[0].content, expected);
    assert_eq!(
        items[0].metadata.as_ref().and_then(|m| m.get("pruned")),
        Some(&json!(true))
    );
}

#[test]
fn preserva_mensagens_do_usuario_e_resultados_pequenos() {
    let pruner = ToolResultPruner::new(ToolResultPruneConfig {
        threshold_chars: 40,
        head_chars: 4,
        tail_chars: 4,
        keep_recent_results: 0,
    })
    .expect("configuração válida");

    let user = ContextItem::new(ContextItemKind::User, "u".repeat(500));
    let small = tool_item("resultado curto");
    let system = ContextItem::new(ContextItemKind::SystemPrompt, "s".repeat(500));
    let mut items = vec![user.clone(), small.clone(), system.clone()];

    let report = pruner.prune(&mut items);

    assert!(report.pruned.is_empty());
    assert_eq!(report.bytes_saved, 0);
    assert_eq!(items[0].content, user.content);
    assert_eq!(items[0].kind, user.kind);
    assert_eq!(items[1].content, small.content);
    assert_eq!(items[2].content, system.content);
}

#[test]
fn definicao_de_ferramenta_nunca_e_podada() {
    let pruner = ToolResultPruner::with_defaults();
    let definition = ContextItem::new(ContextItemKind::Tool, "d".repeat(20_000))
        .with_metadata(json!({"tool_definition": true}));
    let mut items = vec![definition.clone()];

    let report = pruner.prune(&mut items);

    assert!(report.pruned.is_empty());
    assert_eq!(items[0].content, definition.content);
}

#[test]
fn resultados_recentes_permanecem_intocados() {
    let pruner = ToolResultPruner::new(ToolResultPruneConfig {
        threshold_chars: 40,
        head_chars: 2,
        tail_chars: 2,
        keep_recent_results: 1,
    })
    .expect("configuração válida");

    let mut items = vec![tool_item(&"a".repeat(50)), tool_item(&"b".repeat(50))];
    let report = pruner.prune(&mut items);

    assert_eq!(report.pruned.len(), 1);
    assert_eq!(report.pruned[0].index, 0);
    assert!(items[1].content.starts_with("bb"));
}

#[test]
fn configuracao_invalida_e_rejeitada() {
    let error = ToolResultPruner::new(ToolResultPruneConfig {
        threshold_chars: 0,
        head_chars: 0,
        tail_chars: 0,
        keep_recent_results: 0,
    })
    .expect_err("orçamento zero é inválido");
    assert_eq!(error, PruneConfigError::NonPositiveThreshold(0));

    let error = ToolResultPruner::new(ToolResultPruneConfig {
        threshold_chars: 10,
        head_chars: 20,
        tail_chars: 20,
        keep_recent_results: 0,
    })
    .expect_err("orçamento emitido excede o total");
    assert!(matches!(error, PruneConfigError::BudgetTooLarge { .. }));
}

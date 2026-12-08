use std::sync::Arc;

use novidia_team::{
    CompactionHook, ContextBuilder, ContextItem, ContextItemKind, HeuristicTokenCounter, Skill,
    TokenCounter,
};

#[test]
fn builder_keeps_mandatory_items() {
    let compiled = ContextBuilder::new(1000)
        .with_system_prompt("Você é um agente de engenharia.")
        .with_project_instructions("Siga o AGENTS.md do projeto.")
        .with_history("user", "olá")
        .build()
        .expect("contexto");

    assert_eq!(compiled.items.len(), 3);
    assert!(!compiled.truncated);
    assert!(compiled.total_tokens <= 1000);
    assert!(compiled.render().contains("AGENTS.md"));
}

#[test]
fn builder_truncates_when_over_budget() {
    let long = "palavra ".repeat(400);
    let compiled = ContextBuilder::new(120)
        .with_system_prompt("sistema")
        .with_history("user", long.clone())
        .build()
        .expect("contexto");

    assert!(compiled.truncated);
    assert!(compiled.total_tokens <= 120);
    assert!(compiled.render().contains("sistema"));
}

#[test]
fn builder_drops_oldest_history_first() {
    let compiled = ContextBuilder::new(20)
        .with_system_prompt("s")
        .with_history("user", "mensagem antiga bastante longa")
        .with_history("assistant", "resposta antiga bastante longa")
        .with_history("user", "mensagem nova")
        .build()
        .expect("contexto");

    assert!(compiled.total_tokens <= 40);
    let rendered = compiled.render();
    assert!(rendered.contains("mensagem nova"));
    assert!(!rendered.contains("mensagem antiga bastante longa"));
}

#[test]
fn builder_truncates_system_prompt_when_it_alone_exceeds_budget() {
    let compiled = ContextBuilder::new(10)
        .with_system_prompt("sistema ".repeat(200))
        .build()
        .expect("contexto");

    assert!(compiled.truncated);
    assert!(compiled.total_tokens <= 10);
    assert_eq!(compiled.items.len(), 1);
}

#[test]
fn compaction_hook_replaces_history() {
    let hook: CompactionHook = Arc::new(|items: &[ContextItem]| {
        let total: usize = items.iter().map(|item| item.content.len()).sum();
        vec![ContextItem::new(
            ContextItemKind::History,
            format!("resumo do histórico ({total} caracteres)"),
        )]
    });

    let compiled = ContextBuilder::new(500)
        .with_system_prompt("sistema")
        .with_history("user", "primeira mensagem")
        .with_history("user", "segunda mensagem")
        .with_compaction_hook(hook)
        .build()
        .expect("contexto");

    assert!(compiled.compaction_applied);
    assert!(compiled.render().contains("resumo do histórico"));
    assert!(!compiled.render().contains("primeira mensagem"));
}

#[test]
fn skills_are_included_and_prioritized() {
    let compiled = ContextBuilder::new(200)
        .with_system_prompt("sistema")
        .with_skill(Skill::new(
            "revisão",
            "revisar código",
            "Leia o diff antes de comentar.",
        ))
        .build()
        .expect("contexto");

    assert!(compiled.render().contains("revisão"));
    assert!(compiled.render().contains("Leia o diff"));
}

#[test]
fn token_counter_can_be_replaced() {
    struct Fixed;
    impl TokenCounter for Fixed {
        fn count(&self, text: &str) -> usize {
            text.len()
        }
    }

    let compiled = ContextBuilder::new(50)
        .with_token_counter(Arc::new(Fixed))
        .with_system_prompt("12345")
        .with_history("user", "1234567890")
        .build()
        .expect("contexto");

    assert!(compiled.total_tokens <= 50);
    assert_eq!(HeuristicTokenCounter.count("abcdefgh"), 2);
}

#[test]
fn zero_budget_is_rejected() {
    let error = ContextBuilder::new(0)
        .with_system_prompt("sistema")
        .build()
        .expect_err("orçamento zero deve falhar");
    assert!(matches!(error, novidia_team::TeamError::InvalidContext(_)));
}

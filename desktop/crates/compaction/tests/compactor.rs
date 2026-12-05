//! Testes da compactação do histórico.

use std::sync::Arc;

use async_trait::async_trait;
use novidia_agent::{ChatMessage, Role};
use novidia_compaction::{
    CompactionConfig, CompactionError, Compactor, FallbackSummarizer, Summarizer,
};
use novidia_team::{ContextItem, ContextItemKind};

/// Summarizer falso que devolve um texto fixo.
struct FakeSummarizer {
    summary: String,
    fail: bool,
}

#[async_trait]
impl Summarizer for FakeSummarizer {
    async fn summarize(&self, _messages: &[ChatMessage]) -> Result<String, CompactionError> {
        if self.fail {
            return Err(CompactionError::Summarizer("falha proposital".to_owned()));
        }
        Ok(self.summary.clone())
    }
}

fn history() -> Vec<ChatMessage> {
    vec![
        ChatMessage::system("prompt inicial"),
        ChatMessage::assistant("resposta antiga 1"),
        ChatMessage::assistant("resposta antiga 2"),
        ChatMessage::assistant("resposta antiga 3"),
        ChatMessage::user("pergunta atual"),
        ChatMessage::assistant("resposta atual"),
    ]
}

#[tokio::test]
async fn resumo_com_summarizer_falso_substitui_o_bloco_antigo() {
    let compactor = Compactor::new(
        CompactionConfig {
            keep_recent_messages: 2,
            preserve_system_prompt: true,
            preserve_user_messages: true,
        },
        Arc::new(FakeSummarizer {
            summary: "RESUMO FIXO".to_owned(),
            fail: false,
        }),
    );

    let result = compactor
        .compact(&history())
        .await
        .expect("compactação bem-sucedida");

    assert_eq!(result.summary, "RESUMO FIXO");
    assert_eq!(result.compacted_messages, 3);
    assert_eq!(result.retained_messages, 3);
    assert!(result.shadowed_token_count > 0);

    let texts: Vec<String> = result.messages.iter().map(ChatMessage::text).collect();
    assert!(texts.iter().any(|text| text.contains("RESUMO FIXO")));
    assert!(texts.iter().any(|text| text.contains("prompt inicial")));
    assert!(texts.iter().any(|text| text.contains("pergunta atual")));
    assert!(!texts.iter().any(|text| text.contains("resposta antiga 1")));
}

#[tokio::test]
async fn fallback_deterministico_preserva_extremos_do_bloco() {
    let compactor = Compactor::with_fallback(CompactionConfig {
        keep_recent_messages: 2,
        preserve_system_prompt: true,
        preserve_user_messages: true,
    });

    let result = compactor
        .compact(&history())
        .await
        .expect("compactação bem-sucedida");

    assert!(result.summary.contains("resposta antiga 1"));
    assert!(result.summary.contains("resposta antiga 3"));
    assert!(result.summary.contains("mensagens intermediárias omitidas"));
}

#[tokio::test]
async fn historico_sem_bloco_compactavel_devolve_erro() {
    let compactor = Compactor::with_fallback(CompactionConfig::default());
    let curto = vec![ChatMessage::user("só uma mensagem")];

    let error = compactor
        .compact(&curto)
        .await
        .expect_err("não há bloco compactável");
    assert_eq!(error, CompactionError::NothingToCompact);
}

#[tokio::test]
async fn falha_do_summarizer_e_propagada() {
    let compactor = Compactor::new(
        CompactionConfig {
            keep_recent_messages: 2,
            preserve_system_prompt: true,
            preserve_user_messages: true,
        },
        Arc::new(FakeSummarizer {
            summary: String::new(),
            fail: true,
        }),
    );

    let error = compactor
        .compact(&history())
        .await
        .expect_err("summarizer falha");
    assert!(matches!(error, CompactionError::Summarizer(_)));
}

#[tokio::test]
async fn fallback_configuravel_limita_o_tamanho_por_mensagem() {
    let summarizer = FallbackSummarizer::new(novidia_compaction::FallbackConfig {
        head_messages: 1,
        tail_messages: 1,
        max_chars_per_message: 5,
    });
    let resumo = summarizer
        .summarize_block(&[ChatMessage::assistant("abcdefghijklmnop")])
        .expect("bloco não vazio");

    assert!(resumo.contains("assistant: abcde"));
    assert!(!resumo.contains("abcdefghij"));
}

#[tokio::test]
async fn mensagens_do_usuario_sao_preservadas_na_compactacao() {
    let compactor = Compactor::with_fallback(CompactionConfig {
        keep_recent_messages: 1,
        preserve_system_prompt: true,
        preserve_user_messages: true,
    });
    let historico = vec![
        ChatMessage::system("prompt"),
        ChatMessage::user("pedido importante"),
        ChatMessage::assistant("trabalho antigo"),
        ChatMessage::assistant("mais trabalho antigo"),
        ChatMessage::assistant("resposta final"),
    ];

    let result = compactor
        .compact(&historico)
        .await
        .expect("compactação bem-sucedida");

    let textos: Vec<String> = result.messages.iter().map(ChatMessage::text).collect();
    assert!(
        textos
            .iter()
            .any(|texto| texto.contains("pedido importante"))
    );
    assert!(
        result
            .messages
            .iter()
            .any(|mensagem| mensagem.role == Role::System)
    );
}

#[tokio::test]
async fn ordem_do_historico_e_preservada_entre_trechos_compactados() {
    let compactor = Compactor::new(
        CompactionConfig {
            keep_recent_messages: 1,
            preserve_system_prompt: true,
            preserve_user_messages: true,
        },
        Arc::new(FakeSummarizer {
            summary: "RESUMO".to_owned(),
            fail: false,
        }),
    );
    let historico = vec![
        ChatMessage::system("prompt"),
        ChatMessage::assistant("trabalho antigo A"),
        ChatMessage::user("pedido no meio"),
        ChatMessage::assistant("trabalho antigo B"),
        ChatMessage::assistant("resposta final"),
    ];

    let result = compactor
        .compact(&historico)
        .await
        .expect("compactação bem-sucedida");

    // Dois blocos contíguos ("A" e "B") viram dois resumos; a mensagem do
    // usuário permanece entre eles, na posição original.
    assert_eq!(result.compacted_messages, 2);
    assert_eq!(result.retained_messages, 3);
    let textos: Vec<String> = result.messages.iter().map(ChatMessage::text).collect();
    assert_eq!(textos.len(), 5);
    assert!(textos[0].contains("prompt"));
    assert!(textos[1].contains("RESUMO"));
    assert!(textos[2].contains("pedido no meio"));
    assert!(textos[3].contains("RESUMO"));
    assert!(textos[4].contains("resposta final"));
}

#[test]
fn hook_de_contexto_resume_historico_antigo_e_mantem_a_cauda_recente() {
    let compactor = Compactor::with_fallback(CompactionConfig {
        keep_recent_messages: 1,
        preserve_system_prompt: true,
        preserve_user_messages: true,
    });

    let itens = vec![
        ContextItem::new(ContextItemKind::SystemPrompt, "prompt de sistema"),
        ContextItem::new(ContextItemKind::User, "pergunta do usuário"),
        ContextItem::new(ContextItemKind::History, "turno antigo 1"),
        ContextItem::new(ContextItemKind::History, "turno antigo 2"),
        ContextItem::new(ContextItemKind::History, "turno recente"),
    ];

    let hook = compactor.context_hook();
    let resultado = hook(&itens);

    // Prompt e mensagem do usuário preservados; dois turnos antigos viram um
    // resumo e o turno recente permanece literal.
    assert_eq!(resultado.len(), 4);
    assert_eq!(resultado[0].kind, ContextItemKind::SystemPrompt);
    assert_eq!(resultado[1].kind, ContextItemKind::User);
    assert_eq!(resultado[2].kind, ContextItemKind::History);
    assert_eq!(resultado[2].label.as_deref(), Some("history:resumo"));
    assert!(resultado[2].content.contains("Resumo da conversa anterior"));
    assert!(resultado[2].content.contains("turno antigo 1"));
    assert!(resultado[3].content.contains("turno recente"));
    assert!(!resultado[3].content.contains("turno antigo"));
}

#[test]
fn hook_de_contexto_nao_altera_historico_curto() {
    let compactor = Compactor::with_fallback(CompactionConfig {
        keep_recent_messages: 3,
        preserve_system_prompt: true,
        preserve_user_messages: true,
    });

    let itens = vec![
        ContextItem::new(ContextItemKind::History, "turno 1"),
        ContextItem::new(ContextItemKind::History, "turno 2"),
    ];

    let hook = compactor.context_hook();
    let resultado = hook(&itens);

    assert_eq!(resultado.len(), 2);
    assert_eq!(resultado[0].content, "turno 1");
    assert_eq!(resultado[1].content, "turno 2");
}

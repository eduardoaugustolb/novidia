//! Testes do comando de slash `/compact` e da ponte com `novidia-session`.

use novidia_agent::{ChatMessage, Role};
use novidia_compaction::{
    COMPACT_COMMAND_NAME, COMPACT_COMMAND_USAGE, CompactCommandError, CompactionConfig, Compactor,
    chat_messages_from_session, compact_command_descriptor, handle_compact_command,
    session_message_from_chat,
};
use novidia_session::{Message, MessageBlock, MessageRole};

#[tokio::test]
async fn comando_sem_argumentos_compacta_o_historico() {
    let compactor = Compactor::with_fallback(CompactionConfig {
        keep_recent_messages: 1,
        preserve_system_prompt: true,
        preserve_user_messages: true,
    });
    let historico = vec![
        ChatMessage::system("prompt"),
        ChatMessage::assistant("trabalho antigo"),
        ChatMessage::assistant("mais trabalho antigo"),
        ChatMessage::assistant("resposta final"),
    ];

    let outcome = handle_compact_command("", &compactor, &historico)
        .await
        .expect("comando aceito");

    assert_eq!(outcome.compacted_messages, 2);
    assert!(outcome.message.contains("Histórico compactado"));
}

#[tokio::test]
async fn comando_com_argumentos_devolve_uso() {
    let compactor = Compactor::with_fallback(CompactionConfig::default());
    let historico = vec![ChatMessage::user("olá")];

    let error = handle_compact_command(" agora", &compactor, &historico)
        .await
        .expect_err("argumentos são rejeitados");

    assert_eq!(
        error,
        CompactCommandError::Usage(COMPACT_COMMAND_USAGE.to_owned())
    );
}

#[test]
fn descritor_do_comando_esta_estavel() {
    let descriptor = compact_command_descriptor();
    assert_eq!(descriptor.name, COMPACT_COMMAND_NAME);
    assert_eq!(descriptor.name, "compact");
    assert_eq!(
        descriptor.description,
        "Compactar o histórico antigo da conversa"
    );
    assert_eq!(descriptor.usage, COMPACT_COMMAND_USAGE);
}

#[test]
fn ponte_entre_sessao_e_historico_preserva_o_conteudo() {
    let persistidas = vec![Message {
        id: "m1".to_owned(),
        role: MessageRole::User,
        blocks: vec![MessageBlock::Text {
            text: "pergunta".to_owned(),
        }],
        created_at: chrono::Utc::now(),
        usage: None,
    }];

    let historico = chat_messages_from_session(&persistidas);
    assert_eq!(historico.len(), 1);
    assert_eq!(historico[0].role, Role::User);
    assert_eq!(historico[0].text(), "pergunta");

    let de_volta = session_message_from_chat("m2", &historico[0], chrono::Utc::now());
    assert_eq!(de_volta.role, MessageRole::User);
    assert_eq!(de_volta.blocks.len(), 1);
}

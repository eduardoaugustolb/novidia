//! Testes do registro de comandos de slash.

use novidia_agent::{CancellationToken, ToolContext};
use novidia_interaction_tools::{
    BuiltinCommand, CommandRegistry, InteractionError, SlashCommand, SlashHandlerFuture,
};

fn context() -> ToolContext {
    ToolContext::new("call-1", CancellationToken::new())
}

fn echo_command(name: &'static str, description: &'static str) -> SlashCommand {
    SlashCommand::new(name, description, |input: &str, _context: &ToolContext| {
        Box::pin(async move { Ok(input.to_string()) }) as SlashHandlerFuture<'_>
    })
}

#[tokio::test]
async fn resolve_accepts_name_alias_and_unknown_tokens() {
    let mut registry = CommandRegistry::new();
    registry
        .register(
            echo_command("compact", "Compactar o histórico").with_aliases(["压缩", "resumir"]),
        )
        .expect("registro do comando");
    registry
        .register(echo_command("help", "Listar os comandos"))
        .expect("registro do comando");

    assert!(registry.resolve("/compact").is_some());
    assert!(registry.resolve("/压缩").is_some());
    assert!(registry.resolve("/resumir").is_some());
    assert!(registry.resolve("compact").is_some());
    assert!(registry.resolve("/compact extra").is_some());
    assert!(registry.resolve("/unknown").is_none());
    assert!(registry.resolve("").is_none());
    assert_eq!(registry.len(), 2);
}

#[tokio::test]
async fn execute_returns_none_for_unknown_command_and_text_for_known_one() {
    let mut registry = CommandRegistry::new();
    registry
        .register(echo_command("echo", "Repetir o texto"))
        .expect("registro do comando");

    let result = registry
        .execute("/echo olá", &context())
        .await
        .expect("execução do comando");
    assert_eq!(result.as_deref(), Some("olá"));

    let unknown = registry
        .execute("/missing", &context())
        .await
        .expect("execução sem comando");
    assert!(unknown.is_none());

    let plain = registry
        .execute("texto comum", &context())
        .await
        .expect("execução sem comando");
    assert!(plain.is_none());
}

#[tokio::test]
async fn duplicate_and_invalid_registrations_are_rejected() {
    let mut registry = CommandRegistry::new();
    registry
        .register(echo_command("compact", "Compactar o histórico"))
        .expect("registro do comando");

    let duplicate = registry.register(echo_command("compact", "Outro comando"));
    assert!(matches!(
        duplicate,
        Err(InteractionError::DuplicateCommand(_))
    ));

    let alias_clash =
        registry.register(echo_command("resumir", "Outro comando").with_aliases(["compact"]));
    assert!(matches!(
        alias_clash,
        Err(InteractionError::DuplicateCommand(_))
    ));

    let invalid_name = registry.register(echo_command("Compact", "Nome inválido"));
    assert!(matches!(
        invalid_name,
        Err(InteractionError::InvalidCommandName(_))
    ));

    let empty_description = registry.register(echo_command("vazio", "   "));
    assert!(matches!(
        empty_description,
        Err(InteractionError::EmptyDescription(_))
    ));
}

#[tokio::test]
async fn builtin_commands_keep_reference_names_and_aliases() {
    let mut registry = CommandRegistry::new();
    registry
        .register_builtin(
            BuiltinCommand::Compact,
            |_input: &str, _context: &ToolContext| {
                Box::pin(async { Ok("histórico compactado".to_string()) }) as SlashHandlerFuture<'_>
            },
        )
        .expect("registro do comando embutido");

    assert_eq!(
        BuiltinCommand::Compact.definition_id(),
        "@deepseek-ai/dsh-command-compact"
    );
    assert!(registry.resolve("/compact").is_some());
    assert!(registry.resolve("/压缩").is_some());
    let executed = registry
        .execute("/compact", &context())
        .await
        .expect("execução do comando");
    assert_eq!(executed.as_deref(), Some("histórico compactado"));
}

#[tokio::test]
async fn help_command_lists_registered_commands() {
    let mut registry = CommandRegistry::with_help().expect("registro com /help");
    registry
        .register(echo_command("status", "Mostrar o status"))
        .expect("registro do comando");

    let help = registry
        .execute("/help", &context())
        .await
        .expect("execução do comando")
        .expect("comando resolvido");
    assert!(help.contains("/help"));
    assert!(help.contains("/status"));
    assert!(help.contains("Mostrar o status"));
}

#[tokio::test]
async fn clear_and_compact_commands_delegate_to_runtime_hooks() {
    struct Clearer;
    struct Compactor;

    #[async_trait::async_trait]
    impl novidia_interaction_tools::SessionClearer for Clearer {
        async fn clear(&self, _context: &ToolContext) -> Result<String, InteractionError> {
            Ok("histórico limpo".to_string())
        }
    }

    #[async_trait::async_trait]
    impl novidia_interaction_tools::SessionCompactor for Compactor {
        async fn compact(&self, _context: &ToolContext) -> Result<String, InteractionError> {
            Ok("histórico compactado".to_string())
        }
    }

    let mut registry = CommandRegistry::new();
    registry
        .register_clear(std::sync::Arc::new(Clearer))
        .expect("registro do /clear");
    registry
        .register_compact(std::sync::Arc::new(Compactor))
        .expect("registro do /compact");

    assert!(registry.resolve("/clear").is_some());
    let cleared = registry
        .execute("/clear", &context())
        .await
        .expect("execução do /clear")
        .expect("comando resolvido");
    assert_eq!(cleared, "histórico limpo");

    let compacted = registry
        .execute("/compact", &context())
        .await
        .expect("execução do /compact")
        .expect("comando resolvido");
    assert_eq!(compacted, "histórico compactado");
}

#[tokio::test]
async fn handler_failure_is_reported_as_error() {
    let mut registry = CommandRegistry::new();
    registry
        .register(SlashCommand::new(
            "falha",
            "Comando que falha",
            |_input: &str, _context: &ToolContext| {
                Box::pin(async {
                    Err(InteractionError::InvalidQuestion(
                        "falha simulada".to_string(),
                    ))
                }) as SlashHandlerFuture<'_>
            },
        ))
        .expect("registro do comando");

    let result = registry.execute("/falha", &context()).await;
    assert!(matches!(result, Err(InteractionError::InvalidQuestion(_))));
}

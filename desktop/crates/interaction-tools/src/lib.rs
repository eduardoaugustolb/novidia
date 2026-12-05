//! `novidia-interaction-tools` — registro de comandos de slash e tool de
//! pergunta ao usuário do NOVIDIA Harness.
//!
//! O crate porta dois plugins do harness original (TypeScript):
//!
//! - `packages/interaction/commands`: registro de comandos de slash
//!   (`CommandRegistry`, `SlashCommand`) com resolução por nome e por alias.
//! - `packages/interaction/user-questions` e
//!   `packages/interaction/tool-ask-user`: perguntas estruturadas ao usuário e
//!   a tool `ask_user`, que pausa a execução até a resposta chegar.
//!
//! ## Integração com o `novidia-runtime`
//!
//! 1. Crie um [`CommandRegistry`] e registre os comandos que o runtime
//!    suporta. Os comandos de primeira classe do harness original
//!    ([`BuiltinCommand`]) trazem nome, descrição e aliases prontos; o
//!    handler fica a cargo do runtime (`register_builtin`, `register_clear` e
//!    `register_compact`).
//! 2. Crie um [`QuestionSink`] que entregue a [`QuestionRequest`] à interface
//!    nativa e devolva a [`Answer`]. A implementação [`ChannelQuestionSink`]
//!    (canal em memória) serve para testes e executores headless.
//! 3. Registre a tool com [`AskUserTool::register_tools`], que adiciona a tool
//!    `ask_user` ao `novidia_agent::ToolRegistry` do agente.
//! 4. No compositor da sessão, antes de enviar a mensagem ao modelo,
//!    chame [`CommandRegistry::execute`]: uma linha que começa com `/` e
//!    resolve para um comando é tratada pelo handler e não chega ao modelo;
//!    `Ok(None)` devolve a linha ao fluxo normal.
//!
//! O cancelamento chega pelo [`novidia_agent::CancellationToken`] do
//! [`novidia_agent::ToolContext`] e interrompe tanto o handler do comando
//! quanto a espera pela resposta do usuário.
//!
//! ```
//! use novidia_interaction_tools::{CommandRegistry, InteractionError};
//!
//! let mut registry = CommandRegistry::with_help()?;
//! registry.register(
//!     novidia_interaction_tools::SlashCommand::new(
//!         "status",
//!         "Mostrar o status da sessão",
//!         |_input: &str, _context: &novidia_agent::ToolContext| {
//!             Box::pin(async { Ok("sessão ativa".to_string()) })
//!                 as novidia_interaction_tools::SlashHandlerFuture<'_>
//!         },
//!     ),
//! )?;
//! assert!(registry.resolve("/status").is_some());
//! # Ok::<(), InteractionError>(())
//! ```

pub mod commands;
pub mod error;
pub mod questions;

pub use commands::{
    BuiltinCommand, CommandDescriptor, CommandRegistry, ParsedCommand, SessionClearer,
    SessionCompactor, SlashCommand, SlashHandler, SlashHandlerFuture, is_valid_alias,
    is_valid_command_name, parse_command,
};
pub use error::InteractionError;
pub use questions::{
    APPROVE_LABEL, Answer, AnswerItem, AskUserTool, ChannelQuestionSink, InteractionTools,
    Question, QuestionChannel, QuestionOption, QuestionRequest, QuestionSink, REJECT_LABEL,
    ask_approval,
};

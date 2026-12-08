//! `novidia-compaction` — compactação do histórico da conversa e poda de
//! resultados de ferramentas.
//!
//! Porta em Rust dos pacotes `compaction`, `compaction-basic`,
//! `compaction-tool-result-pruner` e `command-compact` do harness original
//! (TypeScript). O crate não fala com o runtime: ele expõe as duas operações
//! como serviços que o `novidia-runtime` liga.
//!
//! ## O que o crate oferece
//!
//! - [`ToolResultPruner`] — poda determinística, sem modelo, de resultados
//!   de ferramenta grandes no contexto ([`ContextItem`]), preservando o
//!   início e o fim do conteúdo e relatando os bytes economizados.
//! - [`Compactor`] — resume os trechos antigos de mensagens e devolve um
//!   histórico novo, usando um [`Summarizer`] plugável (LLM no runtime) ou o
//!   [`FallbackSummarizer`] determinístico. Cada trecho contíguo removido
//!   vira um item de resumo na posição original, preservando a ordem.
//! - [`compact_command_descriptor`] / [`handle_compact_command`] — registro
//!   reutilizável do comando de slash `/compact`.
//! - [`session_bridge`] — tradução entre as mensagens persistidas em
//!   `novidia-session` e o histórico de conversa de `novidia-agent`.
//!
//! ## Como o `novidia-runtime` liga o crate
//!
//! 1. **Poda antes de cada requisição.** Monte o contexto do modelo como
//!    `Vec<ContextItem>` (`novidia_team::context`), aplique
//!    [`ToolResultPruner::prune`] e use o [`PruneReport`] para registrar os
//!    bytes economizados. A poda nunca toca prompts de sistema, instruções
//!    de projeto nem mensagens do usuário.
//! 2. **Compactação explita (`/compact`).** Crie um [`Compactor`] com um
//!    [`Summarizer`] que chame o LLM da sessão (por exemplo, via
//!    [`AgentSummarizer`] sobre um `novidia_agent::ProviderSummarizer`) e
//!    registre [`compact_command_descriptor`] no registro de comandos de
//!    slash do runtime, usando [`handle_compact_command`] como handler. O
//!    histórico devolvido em [`CompactionResult::messages`] substitui o
//!    histórico da sessão.
//! 3. **Compactação automática por pressão.** Antes de um passo do agente,
//!    chame [`Compactor::compact`] quando o orçamento de contexto estourar e
//!    persista o histórico resultante. O
//!    [`Compactor::context_hook`] oferece a variante síncrona para o
//!    `ContextBuilder` de `novidia-team`: ela resume os itens de contexto do
//!    tipo `History` além da cauda recente e mantém os demais tipos intactos.
//!
//! O crate não depende do `novidia-runtime`, e o `novidia-runtime` não
//! precisa ser alterado para que estas peças existam: a ligação acontece
//! apenas por composição das APIs públicas abaixo.

pub mod command;
pub mod compactor;
pub mod fallback;
pub mod pruner;
pub mod session_bridge;

pub use command::{
    COMPACT_COMMAND_NAME, COMPACT_COMMAND_USAGE, CompactCommandDescriptor, CompactCommandError,
    CompactCommandOutcome, compact_command_descriptor, handle_compact_command,
};
pub use compactor::{
    AgentSummarizer, CompactionConfig, CompactionError, CompactionResult, Compactor, Summarizer,
};
pub use fallback::{FallbackConfig, FallbackSummarizer};
pub use pruner::{
    PRUNE_MARKER, PruneConfigError, PruneReport, PrunedItem, ToolResultPruneConfig,
    ToolResultPruner,
};
pub use session_bridge::{
    chat_message_from_session, chat_messages_from_session, content_block_from_session,
    content_block_to_session, session_message_from_chat,
};

/// Reexporta o vocabulário de itens de contexto usado pela poda.
pub use novidia_team::context::{ContextItem, ContextItemKind, TokenCounter};

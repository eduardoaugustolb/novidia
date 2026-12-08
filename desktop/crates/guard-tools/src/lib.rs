//! `novidia-guard-tools` — guardas de loop do agente.
//!
//! Este crate hospeda o porte Rust do plugin `guard/repeat-tool-reminder` do
//! harness original: um detector consultivo que identifica quando o modelo
//! repete a mesma tool com os mesmos argumentos e injeta um lembrete no
//! contexto para quebrar o loop. O guarda nunca bloqueia nem reescreve a
//! chamada; ele apenas enriquece o resultado com um aviso para o modelo.
//!
//! # Integração com o `novidia-runtime`
//!
//! O runtime cria **uma instância de [`RepeatToolReminder`] por agente** (a
//! cadeia de repetições é local à instância, equivalente ao `WeakMap<Agent,
//! Chain>` do original) e a mantém junto do estado do agente.
//!
//! ## Caminho 1 — hook direto no loop do agente (recomendado)
//!
//! O `novidia-runtime` implementa o hook onde a tool call é executada
//! (`AgentLoop::execute_tool_call`/`resolve_tool`):
//!
//! 1. após a execução da tool, chama
//!    [`RepeatToolReminder::observe_with_result`] com o nome da tool, os
//!    argumentos e o resultado da execução;
//! 2. se devolver [`Reminder`], o runtime injeta `reminder.text` como uma
//!    mensagem de contexto do tipo usuário antes do próximo turno do modelo;
//! 3. quando uma nova mensagem do usuário chegar ao agente, chama
//!    [`RepeatToolReminder::reset`], para que uma instrução nova nunca seja
//!    tratada como continuação de um loop anterior.
//!
//! O reminder é apenas um texto: o crate não depende do `novidia-session` nem
//! do `novidia-llm`, e portanto não toca no formato das mensagens — o runtime
//! decide onde injetar o texto.
//!
//! ## Caminho 2 — envolver as tools do registro
//!
//! O crate também oferece [`integration::ReminderTool`], que implementa o
//! trait [`novidia_agent::Tool`] e delega a execução para a tool original.
//! O runtime pode envolver cada tool do [`novidia_agent::ToolRegistry`] com
//! [`integration::wrap`] — ou com [`integration::install_on_registry`], que
//! substitui todos os registros de uma vez — e ler o lembrete no metadata do
//! resultado, na chave [`integration::REMINDER_METADATA_KEY`]. Nesse caminho o
//! runtime continua sendo o responsável por injetar o texto no contexto.
//!
//! ## Equivalências com o original
//!
//! | Original (TypeScript) | Aqui (Rust) |
//! |---|---|
//! | `thresholds` | `Config::threshold` + `Config::detailed_thresholds` |
//! | `include` / `exclude` | `Config::include` / `Config::exclude` (glob `*`) |
//! | `restartCountAfter` | `Config::restart_count_after` |
//! | `argumentsPreviewChars` | `Config::arguments_preview_chars` |
//! | `chains: WeakMap<Agent, Chain>` | uma instância do guarda por agente |
//! | `chains.delete(agent)` no pre-step | [`RepeatToolReminder::reset`] |
//!
//! Desvios do original: o runtime Rust não expõe um gancho `tools/post-execute`
//! com decisão enriquecida, então o crate entrega o lembrete ao runtime em vez
//! de pré-pendê-lo a `additionalContexts`; e o padrão de exclusão do original
//! (`todo_write`) não vem embutido, porque as tools do Rust são registradas
//! pelo host.

pub mod integration;
pub mod repeat;

pub use integration::{
    REMINDER_METADATA_KEY, ReminderTool, SharedReminder, install_on_registry, shared, wrap,
};
pub use repeat::{
    Config, GuardToolsError, Reminder, ReminderKind, RepeatToolReminder, canonicalize,
};

//! `novidia-subagent`: subsistema de subagentes do NOVIDIA Harness.
//!
//! O crate porta o seam de delegação do `deepseek-harness`: um manager que
//! registra filhos por id, aplica o limite de profundidade, isola o contexto
//! interno do filho (o pai recebe apenas o resultado) e expõe quatro tools
//! model-facing — `delegate`, `subagent_list`, `subagent_message` e
//! `subagent_interrupt`.
//!
//! Exemplo de uso pelo agente pai:
//!
//! ```no_run
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! use std::sync::Arc;
//! use novidia_agent::{ChatProvider, ToolRegistry};
//! use novidia_subagent::{
//!     InProcessProvider, SubagentManager, SubagentOptions, register_subagent_tools,
//! };
//!
//! # fn provider() -> Arc<dyn ChatProvider> { unimplemented!() }
//! let manager = SubagentManager::new();
//! manager.register_provider(Arc::new(InProcessProvider::new(provider())))?;
//!
//! let mut tools = ToolRegistry::new();
//! let _registrations = register_subagent_tools(&tools, manager.clone(), "session-pai")?;
//!
//! let result = manager
//!     .run_task("session-pai", "resuma o README", SubagentOptions::new().with_label("resumo"))
//!     .await?;
//! println!("{}", result.output);
//! # Ok(())
//! # }
//! ```

#![warn(missing_docs)]

pub mod error;
pub mod in_process;
pub mod manager;
pub mod provider;
pub mod remote;
pub mod tools;
pub mod types;

pub use error::{SubagentDepthError, SubagentError};
pub use in_process::{InProcessConfig, InProcessProvider, SUBAGENT_DELEGATION_CONTEXT};
pub use manager::{DEFAULT_MAX_DEPTH, SubagentManager};
pub use provider::{SubagentExecution, SubagentProvider, SubagentStartRequest};
pub use remote::{AcpProvider, AcpProviderConfig, SdkProvider, SdkProviderConfig};
pub use tools::{
    DelegateTool, SubagentInterruptTool, SubagentListTool, SubagentMessageTool, SubagentWaitTool,
    register_subagent_tools,
};
pub use types::{
    ChildHandle, SubagentCatalogEntry, SubagentOptions, SubagentResult, SubagentStatus,
};

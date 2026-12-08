//! Capabilities for language servers, controlled execution, spill storage, and external data.

pub mod connector;
pub mod lsp;
pub mod shell;
pub mod spill;
pub mod ssh;

pub use connector::{
    Connector, ConnectorError, ConnectorPage, ConnectorRequest, HttpConnector, LocalFileConnector,
    Redactor,
};
pub use lsp::{
    LspClient, LspClientOptions, LspError, LspManager, LspManagerConfig, LspServerConfig,
};
pub use shell::{AllowAll, ApprovalGate, ShellError, ShellRequest, ShellResult, ShellRunner};
pub use spill::{SpillError, SpillRef, SpillStore, SpillStoreConfig};
pub use ssh::{SshError, SshResult, SshRunner};

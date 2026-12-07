//! Área de trabalho do agente do NOVIDIA Harness.
//!
//! O crate oferece quatro serviços sobre uma única árvore de diretórios:
//!
//! - [`Workspace`]: raiz validada com o layout `sessions/`, `files/`,
//!   `attachments/`, `artifacts/` e `deliverables/`.
//! - [`Document`]: arquivo de texto versionado, com front-matter opcional e
//!   busca por conteúdo.
//! - [`AttachmentStore`]: anexos endereçados por conteúdo (SHA-256), com
//!   metadados, mime detectado e leitura verificada.
//! - [`DeliverableStore`]: entregáveis finais promovidos a partir de
//!   artefatos.
//!
//! Toda operação de arquivo passa por [`SafeFs`], que rejeita escapes da raiz
//! (`..`), caminhos absolutos e links simbólicos.

pub mod attachment;
pub mod deliverable;
pub mod document;
pub mod error;
pub mod fs;
pub mod workspace;

pub use attachment::{Attachment, AttachmentBudget, AttachmentOrigin, AttachmentStore};
pub use deliverable::{Deliverable, DeliverableStatus, DeliverableStore};
pub use document::{Document, DocumentContent, DocumentVersion, SearchMatch, SearchOptions};
pub use error::{Result, WorkspaceError};
pub use fs::{EntryKind, FsEntry, FsMetadata, SafeFs};
pub use workspace::{Workspace, WorkspaceLayout};

/// Versão do layout de diretórios materializado por [`Workspace::create`].
pub const LAYOUT_VERSION: &str = "v1";

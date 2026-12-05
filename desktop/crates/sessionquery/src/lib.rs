//! `novidia-sessionquery`: consulta de sessões do workspace do NOVIDIA Harness.
//!
//! O crate porta as tools de leitura do harness original (`tool-session-list` do
//! pacote `session-query`): `list_workspace`, que lista as sessões do
//! workspace sem abrir o log das conversas, e `list_session`, que mostra o
//! detalhe e as mensagens de uma sessão.
//!
//! # Camadas
//!
//! - [`SessionQueryProvider`] é o seam: ele sabe ler o corpus de sessões.
//!   O `novidia-runtime` implementa esse trait com o storage e o registry de
//!   workspaces que já possui.
//! - [`SessionQueryRuntime`] registra as tools `list_workspace` e
//!   `list_session` em um [`novidia_agent::ToolRegistry`].
//! - [`SessionStoreProvider`] é uma implementação de referência sobre o
//!   [`novidia_session::SessionStore`], útil quando o workspace do runtime é o
//!   corpus inteiro do store.
//!
//! # Integração pelo `novidia-runtime`
//!
//! O runtime deve:
//!
//! 1. Implementar [`SessionQueryProvider`] para o seu storage. O provider
//!    devolve, em [`SessionQueryProvider::list_workspace`], os resumos das
//!    sessões visíveis no workspace (`session_id`, `title`, `workspace_id`,
//!    `archived`, `created_at` e `updated_at`); em
//!    [`SessionQueryProvider::list_session`], o detalhe da sessão com as
//!    mensagens. Sessões inexistentes devem devolver
//!    [`SessionQueryError::SessionNotFound`].
//! 2. Construir o runtime com [`SessionQueryRuntime::new`], passando o
//!    provider como `Arc<dyn SessionQueryProvider>`.
//! 3. Registrar as tools no registry de tools do runtime com
//!    [`SessionQueryRuntime::register_tools`], que devolve `2` quando as duas
//!    tools foram registradas. O runtime deve manter o `SessionQueryRuntime`
//!    vivo: os handles de registration ficam guardados por ele e as tools
//!    permanecem no registry até [`SessionQueryRuntime::unregister_tools`].
//!
//! Exemplo de integração:
//!
//! ```no_run
//! # use std::sync::Arc;
//! # use novidia_agent::ToolRegistry;
//! # use novidia_sessionquery::{SessionQueryProvider, SessionQueryRuntime};
//! # async fn run(provider: Arc<dyn SessionQueryProvider>) -> Result<(), Box<dyn std::error::Error>> {
//! let runtime = SessionQueryRuntime::new(provider);
//! let registry = ToolRegistry::new();
//! runtime.register_tools(&registry)?;
//! # Ok(())
//! # }
//! ```
//!
//! # Semântica das tools
//!
//! `list_workspace` pagina as sessões do workspace: por padrão devolve 20
//! itens, no máximo 100, e filtra apenas as sessões não arquivadas. As
//! sessões são ordenadas pela última atividade, da mais recente para a mais
//! antiga, e o desempate é pelo identificador, em ordem crescente. O filtro
//! `workspace_id` restringe o resultado a um workspace. Nenhuma das leituras
//! de listagem abre o log das conversas.
//!
//! `list_session` devolve os metadados da sessão e uma página das suas
//! mensagens, paginada com os mesmos limites de `list_workspace`.

#![warn(missing_docs)]

pub mod error;
pub mod provider;
pub mod runtime;
pub mod tools;
pub mod types;

pub use error::{Result, SessionQueryError};
pub use provider::{SessionQueryProvider, SessionStoreProvider};
pub use runtime::SessionQueryRuntime;
pub use tools::{DEFAULT_PAGE_LIMIT, ListSessionTool, ListWorkspaceTool, MAX_PAGE_LIMIT};
pub use types::{SessionDetail, SessionMessage, SessionSummary};

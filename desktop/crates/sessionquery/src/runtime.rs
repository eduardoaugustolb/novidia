//! Runtime de consulta: registra as tools no registry do `novidia-agent`.

use std::sync::{Arc, Mutex};

use novidia_agent::{Registration, ToolRegistry, ToolRegistryError};

use crate::error::SessionQueryError;
use crate::provider::SessionQueryProvider;
use crate::tools::{ListSessionTool, ListWorkspaceTool};

/// Registrar as tools de consulta no registry do runtime.
///
/// Mantém as tools `list_workspace` e `list_session` prontas para o
/// `novidia-runtime` registrar no `ToolRegistry` compartilhado.
#[derive(Clone)]
pub struct SessionQueryRuntime {
    provider: Arc<dyn SessionQueryProvider>,
    registrations: Arc<Mutex<Vec<Registration>>>,
}

impl std::fmt::Debug for SessionQueryRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let registered = self
            .registrations
            .lock()
            .map(|registrations| registrations.len())
            .unwrap_or(0);
        f.debug_struct("SessionQueryRuntime")
            .field("registered_tools", &registered)
            .finish()
    }
}

impl SessionQueryRuntime {
    /// Cria o runtime sobre um provider de consulta.
    pub fn new(provider: Arc<dyn SessionQueryProvider>) -> Self {
        Self {
            provider,
            registrations: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Provider usado pelas tools.
    pub fn provider(&self) -> &Arc<dyn SessionQueryProvider> {
        &self.provider
    }

    /// Registra as tools `list_workspace` e `list_session`.
    ///
    /// Devolve quantas tools foram registradas. Se o registry recusar uma das
    /// tools (por exemplo, nome duplicado), a registration anterior é removida
    /// e o erro é devolvido.
    pub fn register_tools(&self, registry: &ToolRegistry) -> Result<usize, SessionQueryError> {
        let list_workspace =
            registry.register(Arc::new(ListWorkspaceTool::new(Arc::clone(&self.provider))));
        let list_workspace = match list_workspace {
            Ok(registration) => registration,
            Err(error) => return Err(registration_error("list_workspace", error)),
        };
        let list_session =
            match registry.register(Arc::new(ListSessionTool::new(Arc::clone(&self.provider)))) {
                Ok(registration) => registration,
                Err(error) => {
                    list_workspace.unregister();
                    return Err(registration_error("list_session", error));
                }
            };

        let mut registrations =
            self.registrations
                .lock()
                .map_err(|_| SessionQueryError::Registration {
                    tool: "list_workspace".to_owned(),
                    message: "registro interno de tools envenenado".to_owned(),
                })?;
        registrations.push(list_workspace);
        registrations.push(list_session);
        Ok(2)
    }

    /// Remove as tools registradas por este runtime.
    ///
    /// Devolve quantas tools foram removidas.
    pub fn unregister_tools(&self) -> usize {
        let Ok(mut registrations) = self.registrations.lock() else {
            return 0;
        };
        let mut removed = 0;
        for registration in registrations.drain(..) {
            if registration.unregister() {
                removed += 1;
            }
        }
        removed
    }
}

fn registration_error(tool: &str, error: ToolRegistryError) -> SessionQueryError {
    SessionQueryError::Registration {
        tool: tool.to_owned(),
        message: error.to_string(),
    }
}

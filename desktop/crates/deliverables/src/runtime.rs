//! Runtime que registra as tools de entregáveis no registro do agente.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use novidia_agent::ToolRegistry;

use crate::error::DeliverableError;
use crate::present::{DeliveryStore, PresentTool};
use crate::workspace_changes::{
    GitWorkspaceChangeProvider, WorkspaceChangeProvider, WorkspaceChangesTool,
};

/// Quantidade padrão de arquivos por chamada da tool `present`.
pub const DEFAULT_MAX_PRESENT_FILES: usize = 8;

/// Quantidade padrão de arquivos listados pela tool `workspace_changes`.
pub const DEFAULT_MAX_CHANGE_FILES: usize = 200;

/// Runtime dos entregáveis.
///
/// Ele é dono da raiz do workspace, dos limites das tools, do provedor das
/// mudanças do workspace e do registro das entregas feitas pela tool
/// `present`.
pub struct DeliverablesRuntime {
    root: PathBuf,
    max_present_files: usize,
    max_change_files: usize,
    provider: Arc<dyn WorkspaceChangeProvider>,
    deliveries: DeliveryStore,
}

impl DeliverablesRuntime {
    /// Cria o runtime usando o diretório de trabalho atual como raiz.
    pub fn new() -> Result<Self, DeliverableError> {
        let root = std::env::current_dir()?;
        Ok(Self::with_root(root))
    }

    /// Cria o runtime sobre uma raiz explícita.
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            max_present_files: DEFAULT_MAX_PRESENT_FILES,
            max_change_files: DEFAULT_MAX_CHANGE_FILES,
            provider: Arc::new(GitWorkspaceChangeProvider::new()),
            deliveries: DeliveryStore::new(),
        }
    }

    /// Troca a raiz do workspace.
    pub fn with_workspace_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.root = root.into();
        self
    }

    /// Define o limite de arquivos por chamada da tool `present`.
    pub fn with_present_limit(mut self, max_files: usize) -> Result<Self, DeliverableError> {
        if max_files == 0 {
            return Err(DeliverableError::InvalidConfig(
                "a tool present exige max_files maior que zero".to_owned(),
            ));
        }
        self.max_present_files = max_files;
        Ok(self)
    }

    /// Define o limite de arquivos listados pela tool `workspace_changes`.
    pub fn with_change_limit(mut self, max_files: usize) -> Result<Self, DeliverableError> {
        if max_files == 0 {
            return Err(DeliverableError::InvalidConfig(
                "a tool workspace_changes exige max_files maior que zero".to_owned(),
            ));
        }
        self.max_change_files = max_files;
        Ok(self)
    }

    /// Troca o provedor das mudanças do workspace.
    pub fn with_change_provider(mut self, provider: Arc<dyn WorkspaceChangeProvider>) -> Self {
        self.provider = provider;
        self
    }

    /// Raiz do workspace.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Registro das entregas feitas pela tool `present`.
    pub fn deliveries(&self) -> &DeliveryStore {
        &self.deliveries
    }

    /// Registra as tools `present` e `workspace_changes` no registro do agente.
    ///
    /// Devolve quantas tools foram registradas (2). Quando o registro da
    /// segunda falha, a primeira é removida para não deixar o registro
    /// pela metade.
    pub fn register_tools(&self, registry: &ToolRegistry) -> Result<usize, DeliverableError> {
        let present = PresentTool::new(
            self.root.clone(),
            self.max_present_files,
            self.deliveries.clone(),
        )?;
        let changes = WorkspaceChangesTool::new(
            self.root.clone(),
            Arc::clone(&self.provider),
            self.max_change_files,
        );
        let first = registry.register(Arc::new(present))?;
        match registry.register(Arc::new(changes)) {
            Ok(second) => {
                let _ = second;
                Ok(2)
            }
            Err(error) => {
                first.unregister();
                Err(DeliverableError::Registration(error))
            }
        }
    }
}

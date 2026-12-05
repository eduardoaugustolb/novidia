//! Raiz da área de trabalho e seu layout de diretórios.

use std::path::{Path, PathBuf};

use crate::error::{Result, WorkspaceError, io_error};
use crate::fs::SafeFs;

/// Diretório de sessões do agente.
pub const SESSIONS_DIR: &str = "sessions";
/// Diretório de documentos gerados.
pub const FILES_DIR: &str = "files";
/// Diretório de anexos.
pub const ATTACHMENTS_DIR: &str = "attachments";
/// Diretório de artefatos intermediários.
pub const ARTIFACTS_DIR: &str = "artifacts";
/// Diretório de entregáveis finais.
pub const DELIVERABLES_DIR: &str = "deliverables";

/// Nomes de diretório exigidos por [`Workspace::open`].
const REQUIRED_DIRS: [&str; 5] = [
    SESSIONS_DIR,
    FILES_DIR,
    ATTACHMENTS_DIR,
    ARTIFACTS_DIR,
    DELIVERABLES_DIR,
];

/// Layout relativo materializado dentro da raiz do workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceLayout {
    /// Sessões do agente.
    pub sessions: PathBuf,
    /// Documentos de texto.
    pub files: PathBuf,
    /// Anexos endereçados por conteúdo.
    pub attachments: PathBuf,
    /// Artefatos intermediários.
    pub artifacts: PathBuf,
    /// Entregáveis promovidos.
    pub deliverables: PathBuf,
}

impl Default for WorkspaceLayout {
    fn default() -> Self {
        Self {
            sessions: PathBuf::from(SESSIONS_DIR),
            files: PathBuf::from(FILES_DIR),
            attachments: PathBuf::from(ATTACHMENTS_DIR),
            artifacts: PathBuf::from(ARTIFACTS_DIR),
            deliverables: PathBuf::from(DELIVERABLES_DIR),
        }
    }
}

/// Área de trabalho do agente.
#[derive(Debug, Clone)]
pub struct Workspace {
    root: PathBuf,
    fs: SafeFs,
}

impl Workspace {
    /// Cria a árvore de diretórios em `root` e devolve o workspace.
    ///
    /// A criação é idempotente: diretórios já existentes são preservados.
    pub fn create(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref();
        std::fs::create_dir_all(root).map_err(|error| io_error(root, error))?;
        let layout = WorkspaceLayout::default();
        for directory in [
            layout.sessions.clone(),
            layout.files.clone(),
            layout.attachments.clone(),
            layout.artifacts.clone(),
            layout.deliverables.clone(),
        ] {
            let path = root.join(&directory);
            std::fs::create_dir_all(&path).map_err(|error| io_error(&path, error))?;
        }
        // Subárvores usados pelo armazenamento de anexos.
        for directory in ["files", "file-objects", "metadata"] {
            let path = root.join(&layout.attachments).join(directory);
            std::fs::create_dir_all(&path).map_err(|error| io_error(&path, error))?;
        }
        let fs = SafeFs::new(root)?;
        Ok(Self {
            root: fs.root().to_path_buf(),
            fs,
        })
    }

    /// Abre um workspace existente, validando a árvore de diretórios.
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref();
        if !root.exists() {
            return Err(WorkspaceError::NotFound {
                path: root.to_path_buf(),
            });
        }
        let fs = SafeFs::new(root)?;
        for directory in REQUIRED_DIRS {
            let path = fs.root().join(directory);
            if !path.is_dir() {
                return Err(WorkspaceError::NotInitialized {
                    path: fs.root().to_path_buf(),
                });
            }
        }
        Ok(Self {
            root: fs.root().to_path_buf(),
            fs,
        })
    }

    /// Raiz canônica do workspace.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Acesso seguro ao filesystem confinado à raiz.
    pub fn fs(&self) -> &SafeFs {
        &self.fs
    }

    /// Layout relativo do workspace.
    pub fn layout(&self) -> WorkspaceLayout {
        WorkspaceLayout::default()
    }

    /// Caminho absoluto do diretório de sessões.
    pub fn sessions_dir(&self) -> PathBuf {
        self.root.join(SESSIONS_DIR)
    }

    /// Caminho absoluto do diretório de documentos.
    pub fn files_dir(&self) -> PathBuf {
        self.root.join(FILES_DIR)
    }

    /// Caminho absoluto do diretório de anexos.
    pub fn attachments_dir(&self) -> PathBuf {
        self.root.join(ATTACHMENTS_DIR)
    }

    /// Caminho absoluto do diretório de artefatos.
    pub fn artifacts_dir(&self) -> PathBuf {
        self.root.join(ARTIFACTS_DIR)
    }

    /// Caminho absoluto do diretório de entregáveis.
    pub fn deliverables_dir(&self) -> PathBuf {
        self.root.join(DELIVERABLES_DIR)
    }

    /// Cria (se necessário) o diretório de uma sessão e devolve seu caminho
    /// absoluto.
    pub async fn ensure_session(&self, session_id: &str) -> Result<PathBuf> {
        let name = sanitize_component(session_id)?;
        let relative = Path::new(SESSIONS_DIR).join(name);
        let path = self.fs.create_dir_all(&relative).await?;
        Ok(path)
    }

    /// Lista os artefatos intermediários produzidos na área de trabalho.
    pub async fn list_artifacts(&self) -> Result<Vec<crate::fs::FsEntry>> {
        self.fs.list_dir(Path::new(ARTIFACTS_DIR)).await
    }
}

/// Converte um identificador arbitrário em um nome de diretório seguro.
pub(crate) fn sanitize_component(value: &str) -> Result<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(WorkspaceError::InvalidPath {
            path: PathBuf::from(value),
            reason: "identifier is empty".to_string(),
        });
    }
    let mut clean = String::with_capacity(trimmed.len());
    for character in trimmed.chars() {
        match character {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.' => clean.push(character),
            _ => clean.push('_'),
        }
    }
    let clean = clean.trim_matches('.').to_string();
    if clean.is_empty() {
        return Err(WorkspaceError::InvalidPath {
            path: PathBuf::from(value),
            reason: "identifier has no usable characters".to_string(),
        });
    }
    Ok(clean)
}

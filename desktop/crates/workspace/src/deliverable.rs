//! Entregáveis finais produzidos pelo agente.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::attachment::{sanitize_file_name, sha256_hex};
use crate::error::{Result, WorkspaceError};
use crate::workspace::{ARTIFACTS_DIR, DELIVERABLES_DIR, Workspace};

/// Arquivo de metadados gravado junto ao payload do entregável.
const METADATA_FILE: &str = "deliverable.json";

/// Ciclo de vida de um entregável.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliverableStatus {
    /// Ainda em produção.
    Draft,
    /// Pronto para entrega.
    Ready,
    /// Já entregue ao usuário.
    Delivered,
    /// A produção falhou.
    Failed,
}

impl DeliverableStatus {
    /// Nome estável do estado, usado em serializações e na interface.
    pub fn as_str(self) -> &'static str {
        match self {
            DeliverableStatus::Draft => "draft",
            DeliverableStatus::Ready => "ready",
            DeliverableStatus::Delivered => "delivered",
            DeliverableStatus::Failed => "failed",
        }
    }
}

/// Registro de um entregável.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deliverable {
    /// Identificador estável do entregável.
    pub id: String,
    /// Nome exibido do arquivo entregue.
    pub name: String,
    /// Caminho do payload, relativo à raiz do workspace.
    pub path: PathBuf,
    /// Estado atual.
    pub status: DeliverableStatus,
    /// Metadados livres descrevendo o entregável.
    #[serde(default)]
    pub metadata: Value,
    /// Tamanho do payload em bytes.
    pub size: u64,
    /// Hash SHA-256 hexadecimal do payload.
    pub sha256: String,
    /// Data de criação (RFC 3339).
    pub created_at: String,
    /// Data da última atualização (RFC 3339).
    pub updated_at: String,
}

/// Armazenamento de entregáveis dentro de um workspace.
#[derive(Debug, Clone)]
pub struct DeliverableStore {
    workspace: Workspace,
}

impl DeliverableStore {
    /// Cria um store sobre um workspace.
    pub fn new(workspace: Workspace) -> Self {
        Self { workspace }
    }

    /// Workspace dono dos entregáveis.
    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// Cria um entregável a partir de bytes arbitrários, em estado rascunho.
    pub async fn create(&self, name: &str, bytes: &[u8], metadata: Value) -> Result<Deliverable> {
        let safe_name = sanitize_file_name(name);
        let id = uuid::Uuid::new_v4().to_string();
        let relative = Path::new(DELIVERABLES_DIR).join(&id).join(&safe_name);
        self.workspace.fs().write_atomic(&relative, bytes).await?;
        let deliverable = Deliverable {
            id,
            name: safe_name,
            path: relative,
            status: DeliverableStatus::Draft,
            metadata,
            size: bytes.len() as u64,
            sha256: sha256_hex(bytes),
            created_at: chrono::Utc::now().to_rfc3339(),
            updated_at: chrono::Utc::now().to_rfc3339(),
        };
        self.write_metadata(&deliverable).await?;
        Ok(deliverable)
    }

    /// Promove um artefato da área `artifacts/` a entregável pronto.
    ///
    /// O artefato é copiado (o original permanece) para
    /// `deliverables/<id>/<nome>` e recebe o estado `ready`.
    pub async fn promote_artifact(
        &self,
        artifact: &Path,
        name: &str,
        metadata: Value,
    ) -> Result<Deliverable> {
        let artifact_relative = self.require_artifact(artifact).await?;
        let bytes = self
            .workspace
            .fs()
            .read_bytes(&artifact_relative, u64::MAX)
            .await?;
        let safe_name = sanitize_file_name(name);
        let id = uuid::Uuid::new_v4().to_string();
        let relative = Path::new(DELIVERABLES_DIR).join(&id).join(&safe_name);
        self.workspace.fs().write_atomic(&relative, &bytes).await?;
        let deliverable = Deliverable {
            id,
            name: safe_name,
            path: relative,
            status: DeliverableStatus::Ready,
            metadata,
            size: bytes.len() as u64,
            sha256: sha256_hex(&bytes),
            created_at: chrono::Utc::now().to_rfc3339(),
            updated_at: chrono::Utc::now().to_rfc3339(),
        };
        self.write_metadata(&deliverable).await?;
        tracing::info!(deliverable_id = %deliverable.id, "artifact promoted to deliverable");
        Ok(deliverable)
    }

    /// Lista os entregáveis registrados.
    pub async fn list(&self) -> Result<Vec<Deliverable>> {
        let root = Path::new(DELIVERABLES_DIR);
        if !self.workspace.fs().exists(root).await? {
            return Ok(Vec::new());
        }
        let mut deliverables = Vec::new();
        for entry in self.workspace.fs().list_dir(root).await? {
            if entry.kind != crate::fs::EntryKind::Directory {
                continue;
            }
            match self.read_metadata(&entry.path).await {
                Ok(Some(deliverable)) => deliverables.push(deliverable),
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(path = %entry.path.display(), %error, "ignoring unreadable deliverable metadata");
                }
            }
        }
        deliverables.sort_by(|left, right| left.created_at.cmp(&right.created_at));
        Ok(deliverables)
    }

    /// Recupera um entregável pelo identificador.
    pub async fn get(&self, id: &str) -> Result<Option<Deliverable>> {
        let relative = Path::new(DELIVERABLES_DIR).join(id);
        if !self.workspace.fs().exists(&relative).await? {
            return Ok(None);
        }
        self.read_metadata(&relative).await
    }

    /// Atualiza o estado de um entregável.
    pub async fn set_status(&self, id: &str, status: DeliverableStatus) -> Result<Deliverable> {
        let mut deliverable = self
            .get(id)
            .await?
            .ok_or_else(|| WorkspaceError::NotFound {
                path: Path::new(DELIVERABLES_DIR).join(id),
            })?;
        deliverable.status = status;
        deliverable.updated_at = chrono::Utc::now().to_rfc3339();
        self.write_metadata(&deliverable).await?;
        Ok(deliverable)
    }

    /// Substitui os metadados de um entregável.
    pub async fn set_metadata(&self, id: &str, metadata: Value) -> Result<Deliverable> {
        let mut deliverable = self
            .get(id)
            .await?
            .ok_or_else(|| WorkspaceError::NotFound {
                path: Path::new(DELIVERABLES_DIR).join(id),
            })?;
        deliverable.metadata = metadata;
        deliverable.updated_at = chrono::Utc::now().to_rfc3339();
        self.write_metadata(&deliverable).await?;
        Ok(deliverable)
    }

    /// Remove o entregável e seu payload.
    pub async fn remove(&self, id: &str) -> Result<()> {
        let relative = Path::new(DELIVERABLES_DIR).join(id);
        if !self.workspace.fs().exists(&relative).await? {
            return Err(WorkspaceError::NotFound { path: relative });
        }
        self.workspace.fs().remove_dir_all(&relative).await
    }

    /// Caminho absoluto do payload do entregável.
    pub fn absolute_path(&self, deliverable: &Deliverable) -> PathBuf {
        self.workspace.root().join(&deliverable.path)
    }

    /// Confere que o caminho informado é um artefato da área `artifacts/`.
    async fn require_artifact(&self, artifact: &Path) -> Result<PathBuf> {
        if artifact.is_absolute() {
            return Err(WorkspaceError::InvalidPath {
                path: artifact.to_path_buf(),
                reason: "artifact paths must be relative to the workspace root".to_string(),
            });
        }
        let artifacts = Path::new(ARTIFACTS_DIR);
        if !artifact.starts_with(artifacts) {
            return Err(WorkspaceError::InvalidPath {
                path: artifact.to_path_buf(),
                reason: format!("artifacts must live under {ARTIFACTS_DIR}/"),
            });
        }
        let resolved = self.workspace.fs().resolve(artifact)?;
        let metadata = self.workspace.fs().metadata(artifact).await?;
        if metadata.kind != crate::fs::EntryKind::File {
            return Err(WorkspaceError::NotRegularFile {
                path: artifact.to_path_buf(),
            });
        }
        self.workspace.fs().relative(&resolved)
    }

    /// Lê os metadados de um entregável a partir do seu diretório.
    async fn read_metadata(&self, directory: &Path) -> Result<Option<Deliverable>> {
        let path = directory.join(METADATA_FILE);
        if !self.workspace.fs().exists(&path).await? {
            return Ok(None);
        }
        let text = self
            .workspace
            .fs()
            .read_to_string(&path, 1024 * 1024)
            .await?;
        let deliverable = serde_json::from_str(&text)?;
        Ok(Some(deliverable))
    }

    /// Grava os metadados de um entregável.
    async fn write_metadata(&self, deliverable: &Deliverable) -> Result<()> {
        let path = Path::new(DELIVERABLES_DIR)
            .join(&deliverable.id)
            .join(METADATA_FILE);
        let json = serde_json::to_string_pretty(deliverable)?;
        self.workspace.fs().write_text_atomic(&path, &json).await
    }
}

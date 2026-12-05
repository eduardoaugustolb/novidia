//! Registro de harnesses remotos.
//!
//! O harness original mantém, no lado do cliente, a lista de harnesses que a
//! aplicação pode alcançar: cada entrada aponta para um host remoto e para a
//! credencial que ele exige. Em Rust esse catálogo é o
//! [`RemotesRegistry`], com CRUD e persistência em JSON.
//!
//! A credencial nunca é guardada aqui: a entrada carrega apenas uma
//! referência (`credential_ref`) para o chaveiro do dono, como no original.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Uma entrada do catálogo de harnesses remotos.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteEntry {
    /// Identificador estável da entrada.
    pub id: String,
    /// Nome legível do harness remoto.
    pub name: String,
    /// URL base do host remoto.
    pub url: String,
    /// Referência da credencial no chaveiro do dono.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_ref: Option<String>,
    /// Etiquetas livres para agrupar e filtrar entradas.
    #[serde(default)]
    pub tags: Vec<String>,
}

impl RemoteEntry {
    /// Cria uma entrada sem credencial e sem etiquetas.
    pub fn new(id: impl Into<String>, name: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            url: url.into(),
            credential_ref: None,
            tags: Vec::new(),
        }
    }

    /// Define a referência da credencial.
    pub fn with_credential_ref(mut self, credential_ref: impl Into<String>) -> Self {
        self.credential_ref = Some(credential_ref.into());
        self
    }

    /// Define as etiquetas.
    pub fn with_tags(mut self, tags: Vec<String>) -> Self {
        self.tags = tags;
        self
    }
}

/// Uma falha do catálogo de remotes.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RemotesError {
    /// A entrada já existe no catálogo.
    #[error("remote already registered: {0}")]
    Duplicate(String),
    /// A entrada não existe no catálogo.
    #[error("remote not found: {0}")]
    NotFound(String),
    /// O catálogo em disco não pôde ser lido ou escrito.
    #[error("failed to {action} the remotes registry at {path}: {message}")]
    Io {
        /// Operação que falhou (`read` ou `write`).
        action: &'static str,
        /// Caminho do arquivo.
        path: PathBuf,
        /// Motivo da falha.
        message: String,
    },
    /// O JSON do catálogo é inválido.
    #[error("invalid remotes registry at {path}: {message}")]
    InvalidJson {
        /// Caminho do arquivo.
        path: PathBuf,
        /// Motivo da rejeição.
        message: String,
    },
}

/// Formato persistido do catálogo.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct RemotesFile {
    #[serde(default)]
    remotes: Vec<RemoteEntry>,
}

/// Catálogo de harnesses remotos com persistência em JSON.
#[derive(Clone, Debug, Default)]
pub struct RemotesRegistry {
    entries: BTreeMap<String, RemoteEntry>,
}

impl RemotesRegistry {
    /// Cria um catálogo vazio.
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    /// Carrega um catálogo de um arquivo JSON.
    ///
    /// Um arquivo inexistente produz um catálogo vazio; um arquivo inválido
    /// é um erro explícito.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, RemotesError> {
        let path = path.as_ref();
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::new());
            }
            Err(error) => {
                return Err(RemotesError::Io {
                    action: "read",
                    path: path.to_path_buf(),
                    message: error.to_string(),
                });
            }
        };
        if text.trim().is_empty() {
            return Ok(Self::new());
        }
        let file: RemotesFile =
            serde_json::from_str(&text).map_err(|error| RemotesError::InvalidJson {
                path: path.to_path_buf(),
                message: error.to_string(),
            })?;
        let mut entries = BTreeMap::new();
        for entry in file.remotes {
            entries.insert(entry.id.clone(), entry);
        }
        Ok(Self { entries })
    }

    /// Grava o catálogo em um arquivo JSON.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), RemotesError> {
        let path = path.as_ref();
        let file = RemotesFile {
            remotes: self.list(),
        };
        let text =
            serde_json::to_string_pretty(&file).map_err(|error| RemotesError::InvalidJson {
                path: path.to_path_buf(),
                message: error.to_string(),
            })?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|error| RemotesError::Io {
                    action: "write",
                    path: path.to_path_buf(),
                    message: error.to_string(),
                })?;
            }
        }
        std::fs::write(path, text).map_err(|error| RemotesError::Io {
            action: "write",
            path: path.to_path_buf(),
            message: error.to_string(),
        })
    }

    /// Entradas do catálogo, em ordem de id.
    pub fn list(&self) -> Vec<RemoteEntry> {
        self.entries.values().cloned().collect()
    }

    /// Entradas que carregam uma etiqueta.
    pub fn list_by_tag(&self, tag: &str) -> Vec<RemoteEntry> {
        self.entries
            .values()
            .filter(|entry| entry.tags.iter().any(|candidate| candidate == tag))
            .cloned()
            .collect()
    }

    /// Lê uma entrada.
    pub fn get(&self, id: &str) -> Option<&RemoteEntry> {
        self.entries.get(id)
    }

    /// Insere uma entrada nova.
    pub fn add(&mut self, entry: RemoteEntry) -> Result<(), RemotesError> {
        if self.entries.contains_key(&entry.id) {
            return Err(RemotesError::Duplicate(entry.id));
        }
        self.entries.insert(entry.id.clone(), entry);
        Ok(())
    }

    /// Substitui uma entrada existente.
    pub fn update(&mut self, entry: RemoteEntry) -> Result<(), RemotesError> {
        if !self.entries.contains_key(&entry.id) {
            return Err(RemotesError::NotFound(entry.id));
        }
        self.entries.insert(entry.id.clone(), entry);
        Ok(())
    }

    /// Insere ou substitui uma entrada.
    pub fn upsert(&mut self, entry: RemoteEntry) {
        self.entries.insert(entry.id.clone(), entry);
    }

    /// Remove uma entrada e devolve o que foi removido.
    pub fn remove(&mut self, id: &str) -> Result<RemoteEntry, RemotesError> {
        self.entries
            .remove(id)
            .ok_or_else(|| RemotesError::NotFound(id.to_string()))
    }

    /// Número de entradas do catálogo.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Indica se o catálogo está vazio.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

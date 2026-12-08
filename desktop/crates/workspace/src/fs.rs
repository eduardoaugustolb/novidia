//! Operações de filesystem confinadas a uma raiz.
//!
//! Toda operação resolve o caminho relativo informado contra a raiz
//! canônica, recusa componentes `..`, caminhos absolutos e links simbólicos,
//! e só então toca o disco.

use std::path::{Component, Path, PathBuf};

use tokio::io::AsyncReadExt;
use uuid::Uuid;

use crate::error::{Result, WorkspaceError, io_error};

/// Tipo de uma entrada listada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// Arquivo regular.
    File,
    /// Diretório.
    Directory,
    /// Link simbólico (nunca seguido).
    Symlink,
    /// Outro tipo (dispositivo, socket, ...).
    Other,
}

/// Entrada listada por [`SafeFs::list_dir`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsEntry {
    /// Nome da entrada dentro do diretório listado.
    pub name: String,
    /// Caminho relativo à raiz do workspace.
    pub path: PathBuf,
    /// Tipo da entrada.
    pub kind: EntryKind,
    /// Tamanho em bytes, quando aplicável.
    pub size: u64,
}

/// Metadados de um alvo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsMetadata {
    /// Tipo do alvo.
    pub kind: EntryKind,
    /// Tamanho em bytes, quando aplicável.
    pub size: u64,
    /// Data de modificação em UTC, quando disponível.
    pub modified: Option<chrono::DateTime<chrono::Utc>>,
}

/// Acesso seguro a uma árvore de diretórios.
#[derive(Debug, Clone)]
pub struct SafeFs {
    root: PathBuf,
}

impl SafeFs {
    /// Abre uma raiz existente e canonicaliza seu caminho.
    pub fn new(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref();
        let canonical = std::fs::canonicalize(root).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                WorkspaceError::NotFound {
                    path: root.to_path_buf(),
                }
            } else {
                io_error(root, error)
            }
        })?;
        Ok(Self { root: canonical })
    }

    /// Raiz canônica confiada.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resolve um caminho relativo contra a raiz, recusando escapes.
    ///
    /// Rejeita componentes `..`, caminhos absolutos e qualquer prefixo
    /// existente que seja link simbólico.
    pub fn resolve(&self, relative: &Path) -> Result<PathBuf> {
        let mut components: Vec<&std::ffi::OsStr> = Vec::new();
        for component in relative.components() {
            match component {
                Component::Normal(part) => components.push(part),
                Component::CurDir => {}
                Component::ParentDir => {
                    return Err(WorkspaceError::PathEscape {
                        path: relative.to_path_buf(),
                    });
                }
                Component::RootDir | Component::Prefix(_) => {
                    return Err(WorkspaceError::InvalidPath {
                        path: relative.to_path_buf(),
                        reason: "absolute paths are not accepted".to_string(),
                    });
                }
            }
        }
        if components.is_empty() {
            return Err(WorkspaceError::InvalidPath {
                path: relative.to_path_buf(),
                reason: "empty path".to_string(),
            });
        }

        let mut current = self.root.clone();
        let mut missing = false;
        for component in components {
            current.push(component);
            if missing {
                // Nenhum descendente de um componente ausente pode existir.
                continue;
            }
            match std::fs::symlink_metadata(&current) {
                Ok(metadata) => {
                    if metadata.file_type().is_symlink() {
                        return Err(WorkspaceError::Symlink {
                            path: relative.to_path_buf(),
                        });
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => missing = true,
                Err(error) => return Err(io_error(&current, error)),
            }
        }
        Ok(current)
    }

    /// Converte um caminho absoluto sob a raiz no relativo correspondente.
    pub fn relative(&self, absolute: &Path) -> Result<PathBuf> {
        let canonical = match std::fs::canonicalize(absolute) {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => absolute.to_path_buf(),
            Err(error) => return Err(io_error(absolute, error)),
        };
        canonical
            .strip_prefix(&self.root)
            .map(Path::to_path_buf)
            .map_err(|_| WorkspaceError::PathEscape {
                path: absolute.to_path_buf(),
            })
    }

    /// Remove o prefixo da raiz de um caminho absoluto sem canonicalizar.
    fn relative_lexical(&self, absolute: &Path) -> Result<PathBuf> {
        absolute
            .strip_prefix(&self.root)
            .map(Path::to_path_buf)
            .map_err(|_| WorkspaceError::PathEscape {
                path: absolute.to_path_buf(),
            })
    }

    /// Verifica se um caminho absoluto está sob a raiz.
    pub fn is_inside(&self, absolute: &Path) -> bool {
        absolute.starts_with(&self.root)
    }

    /// Cria um diretório (e os pais) sob a raiz.
    pub async fn create_dir_all(&self, relative: &Path) -> Result<PathBuf> {
        let target = self.resolve(relative)?;
        tokio::fs::create_dir_all(&target)
            .await
            .map_err(|error| io_error(&target, error))?;
        Ok(target)
    }

    /// Verifica se o alvo existe.
    pub async fn exists(&self, relative: &Path) -> Result<bool> {
        let target = self.resolve(relative)?;
        match tokio::fs::symlink_metadata(&target).await {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(io_error(&target, error)),
        }
    }

    /// Lê os metadados de um alvo.
    pub async fn metadata(&self, relative: &Path) -> Result<FsMetadata> {
        let target = self.resolve(relative)?;
        let metadata = tokio::fs::symlink_metadata(&target)
            .await
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    WorkspaceError::NotFound {
                        path: relative.to_path_buf(),
                    }
                } else {
                    io_error(&target, error)
                }
            })?;
        Ok(FsMetadata {
            kind: entry_kind(&metadata),
            size: metadata.len(),
            modified: metadata.modified().ok().map(chrono::DateTime::from),
        })
    }

    /// Lê bytes com limite de tamanho.
    pub async fn read_bytes(&self, relative: &Path, max_bytes: u64) -> Result<Vec<u8>> {
        let target = self.resolve(relative)?;
        let metadata = tokio::fs::symlink_metadata(&target)
            .await
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    WorkspaceError::NotFound {
                        path: relative.to_path_buf(),
                    }
                } else {
                    io_error(&target, error)
                }
            })?;
        if !metadata.file_type().is_file() {
            return Err(WorkspaceError::NotRegularFile {
                path: relative.to_path_buf(),
            });
        }
        if metadata.len() > max_bytes {
            return Err(WorkspaceError::TooLarge {
                path: relative.to_path_buf(),
                size: metadata.len(),
                limit: max_bytes,
            });
        }
        let mut file = tokio::fs::File::open(&target)
            .await
            .map_err(|error| io_error(&target, error))?;
        let mut buffer = Vec::with_capacity(metadata.len() as usize);
        let read = file
            .read_to_end(&mut buffer)
            .await
            .map_err(|error| io_error(&target, error))?;
        if read as u64 > max_bytes {
            return Err(WorkspaceError::TooLarge {
                path: relative.to_path_buf(),
                size: read as u64,
                limit: max_bytes,
            });
        }
        Ok(buffer)
    }

    /// Lê um arquivo de texto com limite de tamanho.
    pub async fn read_to_string(&self, relative: &Path, max_bytes: u64) -> Result<String> {
        let bytes = self.read_bytes(relative, max_bytes).await?;
        String::from_utf8(bytes).map_err(|error| WorkspaceError::InvalidPath {
            path: relative.to_path_buf(),
            reason: format!("content is not valid UTF-8: {error}"),
        })
    }

    /// Escreve bytes de forma atômica: arquivo temporário no mesmo diretório,
    /// sincronização e `rename` sobre o destino.
    pub async fn write_atomic(&self, relative: &Path, bytes: &[u8]) -> Result<()> {
        let target = self.resolve(relative)?;
        let parent = target.parent().ok_or_else(|| WorkspaceError::InvalidPath {
            path: relative.to_path_buf(),
            reason: "target has no parent directory".to_string(),
        })?;
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|error| io_error(parent, error))?;
        let file_name = target
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| WorkspaceError::InvalidPath {
                path: relative.to_path_buf(),
                reason: "target has no file name".to_string(),
            })?;
        let temporary = parent.join(format!(".{file_name}.{}.tmp", Uuid::new_v4()));
        let outcome = async {
            let mut file = tokio::fs::File::create(&temporary)
                .await
                .map_err(|error| io_error(&temporary, error))?;
            tokio::io::AsyncWriteExt::write_all(&mut file, bytes)
                .await
                .map_err(|error| io_error(&temporary, error))?;
            file.sync_all()
                .await
                .map_err(|error| io_error(&temporary, error))?;
            drop(file);
            tokio::fs::rename(&temporary, &target)
                .await
                .map_err(|error| io_error(&target, error))
        }
        .await;
        if outcome.is_err() {
            let _ = tokio::fs::remove_file(&temporary).await;
        }
        outcome
    }

    /// Escreve texto de forma atômica.
    pub async fn write_text_atomic(&self, relative: &Path, text: &str) -> Result<()> {
        self.write_atomic(relative, text.as_bytes()).await
    }

    /// Copia um arquivo dentro da raiz, de forma atômica.
    pub async fn copy(&self, from: &Path, to: &Path) -> Result<u64> {
        let source = self.resolve(from)?;
        let destination = self.resolve(to)?;
        let parent = destination
            .parent()
            .ok_or_else(|| WorkspaceError::InvalidPath {
                path: to.to_path_buf(),
                reason: "destination has no parent directory".to_string(),
            })?;
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|error| io_error(parent, error))?;
        let file_name = destination
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| WorkspaceError::InvalidPath {
                path: to.to_path_buf(),
                reason: "destination has no file name".to_string(),
            })?;
        let temporary = parent.join(format!(".{file_name}.{}.tmp", Uuid::new_v4()));
        let copied = tokio::fs::copy(&source, &temporary)
            .await
            .map_err(|error| io_error(&source, error));
        let size = match copied {
            Ok(size) => size,
            Err(error) => {
                let _ = tokio::fs::remove_file(&temporary).await;
                return Err(error);
            }
        };
        if let Err(error) = tokio::fs::rename(&temporary, &destination).await {
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(io_error(&destination, error));
        }
        Ok(size)
    }

    /// Renomeia um alvo dentro da raiz.
    pub async fn rename(&self, from: &Path, to: &Path) -> Result<()> {
        let source = self.resolve(from)?;
        let destination = self.resolve(to)?;
        if !source.exists() {
            return Err(WorkspaceError::NotFound {
                path: from.to_path_buf(),
            });
        }
        let parent = destination
            .parent()
            .ok_or_else(|| WorkspaceError::InvalidPath {
                path: to.to_path_buf(),
                reason: "destination has no parent directory".to_string(),
            })?;
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|error| io_error(parent, error))?;
        tokio::fs::rename(&source, &destination)
            .await
            .map_err(|error| io_error(&destination, error))
    }

    /// Remove um arquivo regular.
    pub async fn remove_file(&self, relative: &Path) -> Result<()> {
        let target = self.resolve(relative)?;
        let metadata = tokio::fs::symlink_metadata(&target)
            .await
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    WorkspaceError::NotFound {
                        path: relative.to_path_buf(),
                    }
                } else {
                    io_error(&target, error)
                }
            })?;
        if !metadata.file_type().is_file() {
            return Err(WorkspaceError::NotRegularFile {
                path: relative.to_path_buf(),
            });
        }
        tokio::fs::remove_file(&target)
            .await
            .map_err(|error| io_error(&target, error))
    }

    /// Remove um diretório e seu conteúdo. A raiz do workspace não pode ser
    /// removida.
    pub async fn remove_dir_all(&self, relative: &Path) -> Result<()> {
        let target = self.resolve(relative)?;
        if target == self.root {
            return Err(WorkspaceError::InvalidPath {
                path: relative.to_path_buf(),
                reason: "the workspace root cannot be removed".to_string(),
            });
        }
        let metadata = tokio::fs::symlink_metadata(&target)
            .await
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    WorkspaceError::NotFound {
                        path: relative.to_path_buf(),
                    }
                } else {
                    io_error(&target, error)
                }
            })?;
        if !metadata.file_type().is_dir() {
            return Err(WorkspaceError::InvalidPath {
                path: relative.to_path_buf(),
                reason: "not a directory".to_string(),
            });
        }
        tokio::fs::remove_dir_all(&target)
            .await
            .map_err(|error| io_error(&target, error))
    }

    /// Lista as entradas diretas de um diretório, ignorando `.git`.
    pub async fn list_dir(&self, relative: &Path) -> Result<Vec<FsEntry>> {
        let target = self.resolve(relative)?;
        let mut entries = Vec::new();
        let mut reader = tokio::fs::read_dir(&target).await.map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                WorkspaceError::NotFound {
                    path: relative.to_path_buf(),
                }
            } else {
                io_error(&target, error)
            }
        })?;
        while let Some(entry) = reader
            .next_entry()
            .await
            .map_err(|error| io_error(&target, error))?
        {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == ".git" {
                continue;
            }
            let path = entry.path();
            let metadata = tokio::fs::symlink_metadata(&path)
                .await
                .map_err(|error| io_error(&path, error))?;
            entries.push(FsEntry {
                name,
                path: self.relative_lexical(&path)?,
                kind: entry_kind(&metadata),
                size: metadata.len(),
            });
        }
        entries.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(entries)
    }

    /// Percorre a árvore sob um diretório, devolvendo caminhos relativos e
    /// pulando os nomes ignorados (`.git` por padrão).
    pub fn walk(&self, relative: &Path, ignored: &[&str]) -> Result<Vec<PathBuf>> {
        let root = self.resolve(relative)?;
        let mut results = Vec::new();
        for entry in walkdir::WalkDir::new(&root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|entry| {
                let name = entry.file_name().to_string_lossy();
                !ignored.contains(&name.as_ref())
            })
        {
            let entry = entry.map_err(|error| io_error(&root, error.into()))?;
            if !entry.file_type().is_file() {
                continue;
            }
            results.push(self.relative_lexical(entry.path())?);
        }
        results.sort();
        Ok(results)
    }
}

/// Traduz o tipo de metadados do sistema para [`EntryKind`].
fn entry_kind(metadata: &std::fs::Metadata) -> EntryKind {
    let file_type = metadata.file_type();
    if file_type.is_symlink() {
        EntryKind::Symlink
    } else if file_type.is_dir() {
        EntryKind::Directory
    } else if file_type.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    }
}

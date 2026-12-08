//! Workspace de arquivos do host.
//!
//! Todo acesso a arquivo é relativo a uma raiz de workspace definida na
//! configuração do host. Caminhos que escapam da raiz (traversal `..`,
//! caminho absoluto externo ou symlink para fora) são recusados com erro
//! de requisição inválida.

use std::fs::Metadata;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use crate::error::HostError;

/// Limite de leitura de um arquivo de texto (1 MiB).
pub const MAX_FILE_BYTES: usize = 1024 * 1024;
/// Profundidade máxima aceita na listagem recursiva.
pub const MAX_LIST_DEPTH: usize = 16;
/// Profundidade máxima percorrida pela busca textual.
pub const MAX_SEARCH_DEPTH: usize = 16;
/// Limite padrão de resultados da busca textual.
pub const DEFAULT_SEARCH_LIMIT: usize = 100;
/// Limite máximo de resultados da busca textual.
pub const MAX_SEARCH_LIMIT: usize = 1000;

/// Raiz confinada do workspace.
#[derive(Clone, Debug)]
pub struct Workspace {
    root: PathBuf,
}

impl Workspace {
    /// Abre um workspace em `root`, canonicalizando a raiz.
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, HostError> {
        let root = root.into();
        let canonical = root.canonicalize().map_err(|error| {
            HostError::Invalid(format!("workspace inválido `{}`: {error}", root.display()))
        })?;
        if !canonical.is_dir() {
            return Err(HostError::Invalid(format!(
                "workspace `{}` não é um diretório",
                canonical.display()
            )));
        }
        Ok(Self { root: canonical })
    }

    /// Raiz canônica do workspace.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resolve um caminho pedido dentro da raiz do workspace.
    pub fn resolve(&self, requested: Option<&str>) -> Result<PathBuf, HostError> {
        let raw = requested.unwrap_or_default().trim();
        if raw.is_empty() {
            return Ok(self.root.clone());
        }
        let requested_path = Path::new(raw);
        let joined = if requested_path.is_absolute() {
            requested_path.to_path_buf()
        } else {
            for component in requested_path.components() {
                match component {
                    Component::ParentDir => {
                        return Err(HostError::Invalid(format!(
                            "path traversal rejeitado: `{raw}`"
                        )));
                    }
                    Component::Prefix(_) | Component::RootDir => {
                        return Err(HostError::Invalid(format!("caminho inválido: `{raw}`")));
                    }
                    _ => {}
                }
            }
            self.root.join(requested_path)
        };
        let normalized = normalize(&joined);
        if !normalized.starts_with(&self.root) {
            return Err(HostError::Invalid(format!(
                "caminho fora do workspace: `{raw}`"
            )));
        }
        if let Ok(canonical) = normalized.canonicalize()
            && !canonical.starts_with(&self.root)
        {
            return Err(HostError::Invalid(format!(
                "caminho fora do workspace: `{raw}`"
            )));
        }
        Ok(normalized)
    }

    /// Lista as entradas de um diretório do workspace.
    pub async fn list(
        &self,
        path: Option<&str>,
        depth: Option<usize>,
    ) -> Result<WorkspaceListing, HostError> {
        let root = self.resolve(path)?;
        if !root.is_dir() {
            return Err(HostError::Invalid(format!(
                "`{}` não é um diretório",
                root.display()
            )));
        }
        let depth = depth.unwrap_or(1).min(MAX_LIST_DEPTH);
        let mut entries = Vec::new();
        list_dir(&root, &self.root, depth, &mut entries)?;
        entries.sort_by(|left, right| {
            left.kind
                .cmp(&right.kind)
                .then_with(|| left.name.cmp(&right.name))
                .then_with(|| left.path.cmp(&right.path))
        });
        Ok(WorkspaceListing {
            path: relative_path(&self.root, &root),
            depth,
            entries,
        })
    }

    /// Lê um arquivo de texto do workspace.
    pub async fn read_file(&self, path: Option<&str>) -> Result<WorkspaceFile, HostError> {
        let target = self.resolve(path)?;
        let metadata = tokio::fs::metadata(&target).await?;
        if metadata.is_dir() {
            return Err(HostError::Invalid(format!(
                "`{}` é um diretório",
                target.display()
            )));
        }
        let size = metadata.len();
        let truncated = size > MAX_FILE_BYTES as u64;
        let bytes = read_prefix(&target, MAX_FILE_BYTES).await?;
        if bytes.contains(&0) {
            return Err(HostError::PayloadTooLarge(format!(
                "`{}` parece ser um arquivo binário",
                relative_path(&self.root, &target)
            )));
        }
        let content = match String::from_utf8(bytes.clone()) {
            Ok(text) => text,
            Err(error) => {
                if truncated {
                    String::from_utf8_lossy(error.as_bytes()).into_owned()
                } else {
                    return Err(HostError::PayloadTooLarge(format!(
                        "`{}` não é um arquivo de texto UTF-8",
                        relative_path(&self.root, &target)
                    )));
                }
            }
        };
        Ok(WorkspaceFile {
            path: relative_path(&self.root, &target),
            content,
            encoding: "utf8".to_string(),
            truncated,
            size,
        })
    }

    /// Procura um texto nos arquivos do workspace.
    pub async fn search(
        &self,
        query: &str,
        path: Option<&str>,
        limit: Option<usize>,
    ) -> Result<WorkspaceSearch, HostError> {
        if query.trim().is_empty() {
            return Err(HostError::Invalid("busca sem texto".to_string()));
        }
        let root = self.resolve(path)?;
        if !root.is_dir() {
            return Err(HostError::Invalid(format!(
                "`{}` não é um diretório",
                root.display()
            )));
        }
        let limit = limit.unwrap_or(DEFAULT_SEARCH_LIMIT).min(MAX_SEARCH_LIMIT);
        let mut matches = Vec::new();
        let needle = query.to_lowercase();
        let mut pending = vec![(root.clone(), MAX_SEARCH_DEPTH)];
        while let Some((directory, remaining_depth)) = pending.pop() {
            if matches.len() >= limit {
                break;
            }
            let mut children = Vec::new();
            for child in std::fs::read_dir(&directory)? {
                let child = child?;
                children.push(child.path());
            }
            children.sort();
            for child in children {
                if matches.len() >= limit {
                    break;
                }
                let metadata = match std::fs::symlink_metadata(&child) {
                    Ok(metadata) => metadata,
                    Err(_) => continue,
                };
                if metadata.is_dir() {
                    if remaining_depth > 1 {
                        pending.push((child, remaining_depth - 1));
                    }
                    continue;
                }
                if metadata.len() > MAX_FILE_BYTES as u64 {
                    continue;
                }
                let bytes = match tokio::fs::read(&child).await {
                    Ok(bytes) => bytes,
                    Err(_) => continue,
                };
                if bytes.contains(&0) {
                    continue;
                }
                let Ok(text) = String::from_utf8(bytes) else {
                    continue;
                };
                let relative = relative_path(&self.root, &child);
                for (index, line) in text.lines().enumerate() {
                    let lowered = line.to_lowercase();
                    let Some(column) = lowered.find(&needle) else {
                        continue;
                    };
                    matches.push(WorkspaceMatch {
                        path: relative.clone(),
                        line: index + 1,
                        column: lowered[..column].chars().count() + 1,
                        text: line.to_string(),
                    });
                    if matches.len() >= limit {
                        break;
                    }
                }
            }
        }
        Ok(WorkspaceSearch { matches })
    }
}

/// Listagem de um diretório do workspace.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceListing {
    /// Caminho listado, relativo à raiz do workspace.
    pub path: String,
    /// Profundidade usada na listagem.
    pub depth: usize,
    /// Entradas encontradas.
    pub entries: Vec<WorkspaceEntry>,
}

/// Uma entrada de diretório do workspace.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceEntry {
    /// Nome da entrada.
    pub name: String,
    /// Caminho relativo à raiz do workspace.
    pub path: String,
    /// `file` ou `dir`.
    pub kind: String,
    /// Tamanho em bytes (zero para diretórios).
    pub size: u64,
    /// Data de modificação em milissegundos desde a época Unix.
    #[serde(rename = "modified_ms")]
    pub modified_ms: u64,
}

/// Conteúdo de um arquivo de texto do workspace.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFile {
    /// Caminho do arquivo, relativo à raiz do workspace.
    pub path: String,
    /// Conteúdo textual do arquivo.
    pub content: String,
    /// Codificação do conteúdo; sempre `utf8`.
    pub encoding: String,
    /// Se o conteúdo foi truncado pelo limite de leitura.
    pub truncated: bool,
    /// Tamanho total do arquivo em bytes.
    pub size: u64,
}

/// Resultado de uma busca textual.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSearch {
    /// Ocorrências encontradas.
    pub matches: Vec<WorkspaceMatch>,
}

/// Uma ocorrência de busca textual.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceMatch {
    /// Caminho do arquivo, relativo à raiz do workspace.
    pub path: String,
    /// Número da linha (começando em 1).
    pub line: usize,
    /// Coluna da ocorrência (começando em 1).
    pub column: usize,
    /// Texto da linha encontrada.
    pub text: String,
}

fn list_dir(
    directory: &Path,
    root: &Path,
    remaining_depth: usize,
    entries: &mut Vec<WorkspaceEntry>,
) -> Result<(), HostError> {
    let mut children = Vec::new();
    for child in std::fs::read_dir(directory)? {
        let child = child?;
        children.push(child.path());
    }
    for child in children {
        let metadata = match std::fs::symlink_metadata(&child) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        let kind = if metadata.is_dir() { "dir" } else { "file" };
        entries.push(WorkspaceEntry {
            name: child
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path: relative_path(root, &child),
            kind: kind.to_string(),
            size: if metadata.is_dir() { 0 } else { metadata.len() },
            modified_ms: modified_ms(&metadata),
        });
        if metadata.is_dir() && remaining_depth > 1 {
            list_dir(&child, root, remaining_depth - 1, entries)?;
        }
    }
    Ok(())
}

async fn read_prefix(path: &Path, limit: usize) -> Result<Vec<u8>, HostError> {
    use tokio::io::AsyncReadExt;
    let file = tokio::fs::File::open(path).await?;
    let mut buffer = Vec::new();
    file.take(limit as u64).read_to_end(&mut buffer).await?;
    Ok(buffer)
}

fn modified_ms(metadata: &Metadata) -> u64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Caminho relativo à raiz do workspace, sempre com `/` como separador.
fn relative_path(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let text = relative.to_string_lossy().replace('\\', "/");
    if text.is_empty() {
        ".".to_string()
    } else {
        text
    }
}

/// Normalização lexical de um caminho (sem tocar no disco).
fn normalize(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

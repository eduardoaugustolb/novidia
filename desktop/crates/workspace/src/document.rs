//! Documentos de texto do workspace: leitura, escrita versionada,
//! front-matter e busca por conteúdo.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::attachment::is_text_path;
use crate::error::{Result, WorkspaceError};
use crate::workspace::{FILES_DIR, Workspace};

/// Limite padrão de leitura de um documento.
pub const MAX_DOCUMENT_BYTES: u64 = 8 * 1024 * 1024;
/// Limite padrão de tamanho de arquivo considerado na busca.
pub const MAX_SEARCH_FILE_BYTES: u64 = 1024 * 1024;

/// Diretório interno onde o histórico de versões é mantido.
const HISTORY_DIR: &str = ".history";
/// Delimitador do front-matter.
const FRONT_MATTER_DELIMITER: &str = "---";

/// Conteúdo de um documento: front-matter opcional e corpo em texto.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentContent {
    /// Metadados opcionais em JSON, guardados no preâmbulo delimitado por `---`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub front_matter: Option<Value>,
    /// Corpo do documento.
    pub body: String,
}

impl DocumentContent {
    /// Documento sem front-matter.
    pub fn text(body: impl Into<String>) -> Self {
        Self {
            front_matter: None,
            body: body.into(),
        }
    }

    /// Documento com front-matter JSON.
    pub fn with_front_matter(front_matter: Value, body: impl Into<String>) -> Self {
        Self {
            front_matter: Some(front_matter),
            body: body.into(),
        }
    }

    /// Serializa o documento no formato stored.
    pub fn to_text(&self) -> Result<String> {
        Ok(match &self.front_matter {
            None => self.body.clone(),
            Some(value) => {
                let json = serde_json::to_string_pretty(value)?;
                format!(
                    "{FRONT_MATTER_DELIMITER}\n{json}\n{FRONT_MATTER_DELIMITER}\n{body}",
                    body = self.body
                )
            }
        })
    }
}

/// Uma versão salva no histórico do documento.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentVersion {
    /// Número sequencial da versão (1 é a primeira).
    pub number: u32,
    /// Caminho do snapshot relativo à raiz do workspace.
    pub path: PathBuf,
    /// Tamanho do snapshot em bytes.
    pub size: u64,
    /// Data de gravação do snapshot.
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// Opções de busca por conteúdo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchOptions {
    /// Distingue maiúsculas de minúsculas.
    pub case_sensitive: bool,
    /// Número máximo de ocorrências devolvidas.
    pub limit: usize,
    /// Tamanho máximo de arquivo examinado.
    pub max_file_bytes: u64,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            case_sensitive: false,
            limit: 200,
            max_file_bytes: MAX_SEARCH_FILE_BYTES,
        }
    }
}

/// Uma ocorrência de conteúdo dentro de um documento.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchMatch {
    /// Caminho do documento relativo à raiz do workspace.
    pub document: PathBuf,
    /// Número da linha (base 1).
    pub line: usize,
    /// Conteúdo da linha encontrada.
    pub text: String,
}

/// Um arquivo de texto do workspace, relativo ao diretório `files/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    relative_path: PathBuf,
}

impl Document {
    /// Cria um documento a partir de um caminho relativo a `files/`.
    ///
    /// O caminho não pode ser absoluto nem conter `..`.
    pub fn new(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if path.as_os_str().is_empty() {
            return Err(WorkspaceError::InvalidPath {
                path: path.to_path_buf(),
                reason: "empty document path".to_string(),
            });
        }
        if path.is_absolute() {
            return Err(WorkspaceError::InvalidPath {
                path: path.to_path_buf(),
                reason: "absolute document paths are not accepted".to_string(),
            });
        }
        for component in path.components() {
            match component {
                std::path::Component::Normal(_) => {}
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    return Err(WorkspaceError::PathEscape {
                        path: path.to_path_buf(),
                    });
                }
                _ => {
                    return Err(WorkspaceError::InvalidPath {
                        path: path.to_path_buf(),
                        reason: "unsupported path component".to_string(),
                    });
                }
            }
        }
        Ok(Self {
            relative_path: path.to_path_buf(),
        })
    }

    /// Caminho relativo dentro do diretório `files/`.
    pub fn path(&self) -> &Path {
        &self.relative_path
    }

    /// Caminho relativo à raiz do workspace.
    pub fn workspace_path(&self) -> PathBuf {
        Path::new(FILES_DIR).join(&self.relative_path)
    }

    /// Lê o documento e separa front-matter e corpo.
    pub async fn read(&self, workspace: &Workspace) -> Result<DocumentContent> {
        let text = workspace
            .fs()
            .read_to_string(&self.workspace_path(), MAX_DOCUMENT_BYTES)
            .await?;
        parse_document(&text)
    }

    /// Grava o documento e registra a nova versão no histórico.
    ///
    /// Cada gravação guarda uma cópia do conteúdo em
    /// `files/.history/<documento>/<n>.md`, numerada sequencialmente.
    pub async fn write(
        &self,
        workspace: &Workspace,
        content: &DocumentContent,
    ) -> Result<DocumentVersion> {
        let text = content.to_text()?;
        let number = self.next_version_number(workspace).await?;
        let snapshot = self.history_dir().join(format!("{number:04}.md"));
        workspace.fs().write_text_atomic(&snapshot, &text).await?;
        let target = self.workspace_path();
        workspace.fs().write_text_atomic(&target, &text).await?;
        Ok(DocumentVersion {
            number,
            path: snapshot,
            size: text.len() as u64,
            created_at: chrono::Utc::now(),
        })
    }

    /// Grava texto simples, sem front-matter.
    pub async fn write_text(&self, workspace: &Workspace, text: &str) -> Result<DocumentVersion> {
        self.write(workspace, &DocumentContent::text(text)).await
    }

    /// Lista as versões guardadas no histórico, da mais antiga para a mais nova.
    pub async fn versions(&self, workspace: &Workspace) -> Result<Vec<DocumentVersion>> {
        let directory = self.history_dir();
        if !workspace.fs().exists(&directory).await? {
            return Ok(Vec::new());
        }
        let mut versions = Vec::new();
        for entry in workspace.fs().list_dir(&directory).await? {
            if entry.kind != crate::fs::EntryKind::File {
                continue;
            }
            let Some(number) = entry
                .name
                .strip_suffix(".md")
                .and_then(|stem| stem.parse::<u32>().ok())
            else {
                continue;
            };
            let modified = workspace
                .fs()
                .metadata(&entry.path)
                .await
                .ok()
                .and_then(|metadata| metadata.modified)
                .unwrap_or_else(chrono::Utc::now);
            versions.push(DocumentVersion {
                number,
                path: entry.path,
                size: entry.size,
                created_at: modified,
            });
        }
        versions.sort_by_key(|version| version.number);
        Ok(versions)
    }

    /// Restaura uma versão do histórico, gravando-a como nova versão.
    pub async fn restore(&self, workspace: &Workspace, version: u32) -> Result<DocumentVersion> {
        let snapshot = self.history_dir().join(format!("{version:04}.md"));
        let text = workspace
            .fs()
            .read_to_string(&snapshot, MAX_DOCUMENT_BYTES)
            .await?;
        let content = parse_document(&text)?;
        self.write(workspace, &content).await
    }

    /// Remove o documento e o seu histórico.
    pub async fn delete(&self, workspace: &Workspace) -> Result<()> {
        let target = self.workspace_path();
        if workspace.fs().exists(&target).await? {
            workspace.fs().remove_file(&target).await?;
        }
        let history = self.history_dir();
        if workspace.fs().exists(&history).await? {
            workspace.fs().remove_dir_all(&history).await?;
        }
        Ok(())
    }

    /// Busca ocorrências de `query` no conteúdo dos documentos.
    pub async fn search(
        workspace: &Workspace,
        query: &str,
        options: &SearchOptions,
    ) -> Result<Vec<SearchMatch>> {
        let mut matches = Vec::new();
        if query.is_empty() {
            return Ok(matches);
        }
        let needle = if options.case_sensitive {
            query.to_string()
        } else {
            query.to_lowercase()
        };
        let files = workspace
            .fs()
            .walk(Path::new(FILES_DIR), &[".git", HISTORY_DIR])?;
        for path in files {
            if matches.len() >= options.limit {
                break;
            }
            if !is_text_path(&path) {
                continue;
            }
            let Ok(text) = workspace
                .fs()
                .read_to_string(&path, options.max_file_bytes)
                .await
            else {
                continue;
            };
            for (index, line) in text.lines().enumerate() {
                if matches.len() >= options.limit {
                    break;
                }
                let haystack = if options.case_sensitive {
                    line.to_string()
                } else {
                    line.to_lowercase()
                };
                if haystack.contains(&needle) {
                    matches.push(SearchMatch {
                        document: path.clone(),
                        line: index + 1,
                        text: line.to_string(),
                    });
                }
            }
        }
        Ok(matches)
    }

    /// Diretório do histórico deste documento, relativo à raiz do workspace.
    ///
    /// O nome do arquivo vira um diretório (`relatorios/resultado.md` vira
    /// `files/.history/relatorios/resultado/`), para que as versões possam ter
    /// nomes próprios.
    fn history_dir(&self) -> PathBuf {
        let file_name = self
            .relative_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("documento");
        let stem = Path::new(file_name)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("documento");
        let mut directory = Path::new(FILES_DIR).join(HISTORY_DIR);
        if let Some(parent) = self.relative_path.parent() {
            directory = directory.join(parent);
        }
        directory.join(stem)
    }

    /// Calcula o próximo número de versão disponível.
    async fn next_version_number(&self, workspace: &Workspace) -> Result<u32> {
        let versions = self.versions(workspace).await?;
        Ok(versions.last().map_or(1, |version| version.number + 1))
    }
}

/// Separa front-matter e corpo de um documento stored.
pub fn parse_document(text: &str) -> Result<DocumentContent> {
    let source = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(rest) = source.strip_prefix(FRONT_MATTER_DELIMITER) else {
        return Ok(DocumentContent::text(text.to_string()));
    };
    let rest = rest
        .strip_prefix('\n')
        .or_else(|| rest.strip_prefix("\r\n"))
        .ok_or_else(|| WorkspaceError::InvalidFrontMatter {
            reason: "the opening delimiter must be followed by a line break".to_string(),
        })?;

    let mut offset = 0usize;
    let mut front_matter = String::new();
    let mut body_start = None;
    for line in rest.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']).trim_end() == FRONT_MATTER_DELIMITER {
            body_start = Some(offset + line.len());
            break;
        }
        front_matter.push_str(line);
        offset += line.len();
    }
    let Some(body_start) = body_start else {
        return Err(WorkspaceError::InvalidFrontMatter {
            reason: "the closing '---' delimiter is missing".to_string(),
        });
    };
    let value: Value = serde_json::from_str(&front_matter).map_err(|error| {
        WorkspaceError::InvalidFrontMatter {
            reason: error.to_string(),
        }
    })?;
    if !value.is_object() {
        return Err(WorkspaceError::InvalidFrontMatter {
            reason: "the front matter must be a JSON object".to_string(),
        });
    }
    Ok(DocumentContent {
        front_matter: Some(value),
        body: rest[body_start..].to_string(),
    })
}

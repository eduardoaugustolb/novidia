//! Anexos do agente: armazenamento endereçado por conteúdo, metadados e
//! leitura verificada.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Result, WorkspaceError};
use crate::workspace::{ATTACHMENTS_DIR, Workspace};

/// Subdiretório com os objetos imutáveis (um por hash).
const OBJECTS_DIR: &str = "file-objects";
/// Subdiretório com os aliases legíveis (um por hash + nome original).
const ALIASES_DIR: &str = "files";
/// Subdiretório com os metadados serializados.
const METADATA_DIR: &str = "metadata";
/// MIME usado quando a extensão não é reconhecida.
pub const DEFAULT_MIME: &str = "application/octet-stream";

/// Origem de um anexo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AttachmentOrigin {
    /// Enviado pelo usuário.
    Upload,
    /// Produzido pelo agente.
    Generated,
    /// Produzido por uma ferramenta específica.
    Tool {
        /// Nome da ferramenta.
        name: String,
    },
    /// Referenciado de fora do workspace.
    External {
        /// Caminho de origem.
        path: String,
    },
}

/// Registro de um anexo armazenado no workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    /// Identificador `sha256:<hex>` do conteúdo.
    pub id: String,
    /// Nome exibido, sanitizado para uso em disco.
    pub name: String,
    /// MIME detectado pela extensão.
    pub mime: String,
    /// Tamanho em bytes.
    pub size: u64,
    /// Hash SHA-256 hexadecimal do conteúdo.
    pub sha256: String,
    /// Origem do anexo.
    pub origin: AttachmentOrigin,
    /// Caminho do alias legível, relativo à raiz do workspace.
    pub stored_path: PathBuf,
    /// Indica se o conteúdo é texto.
    pub is_text: bool,
    /// Data de gravação (RFC 3339).
    pub created_at: String,
}

/// Orçamento de contexto ao renderizar anexos para o modelo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentBudget {
    /// Limite de caracteres para incluir um anexo de texto na íntegra.
    pub max_inline_chars: usize,
    /// Caracteres iniciais preservados na prévia de anexos grandes.
    pub preview_head_chars: usize,
    /// Caracteres finais preservados na prévia de anexos grandes.
    pub preview_tail_chars: usize,
    /// Orçamento total de caracteres somando todos os anexos do turno.
    pub max_total_context_chars: usize,
}

impl Default for AttachmentBudget {
    fn default() -> Self {
        Self {
            max_inline_chars: 6_000,
            preview_head_chars: 2_500,
            preview_tail_chars: 1_000,
            max_total_context_chars: 16_000,
        }
    }
}

/// Armazenamento de anexos dentro de um workspace.
#[derive(Debug, Clone)]
pub struct AttachmentStore {
    workspace: Workspace,
}

impl AttachmentStore {
    /// Cria um store sobre um workspace.
    pub fn new(workspace: Workspace) -> Self {
        Self { workspace }
    }

    /// Workspace dono dos anexos.
    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// Armazena bytes e devolve o registro do anexo.
    ///
    /// O conteúdo é gravado de forma idempotente: o mesmo conteúdo produz
    /// sempre o mesmo identificador.
    pub async fn save(
        &self,
        name: &str,
        bytes: &[u8],
        origin: AttachmentOrigin,
    ) -> Result<Attachment> {
        let safe_name = sanitize_file_name(name);
        let digest = sha256_hex(bytes);
        let object = self.object_path(&digest);
        let alias = self.alias_path(&digest, &safe_name);

        self.workspace.fs().write_atomic(&object, bytes).await?;
        self.workspace.fs().write_atomic(&alias, bytes).await?;

        let attachment = Attachment {
            id: format!("sha256:{digest}"),
            name: safe_name,
            mime: detect_mime(Path::new(name)),
            size: bytes.len() as u64,
            sha256: digest,
            origin,
            stored_path: alias,
            is_text: is_text_name(name, &detect_mime(Path::new(name))),
            created_at: chrono::Utc::now().to_rfc3339(),
        };
        self.write_metadata(&attachment).await?;
        tracing::debug!(attachment_id = %attachment.id, "attachment stored");
        Ok(attachment)
    }

    /// Armazena texto.
    pub async fn save_text(
        &self,
        name: &str,
        text: &str,
        origin: AttachmentOrigin,
    ) -> Result<Attachment> {
        self.save(name, text.as_bytes(), origin).await
    }

    /// Lê os bytes do anexo e verifica tamanho e hash.
    pub async fn load(&self, attachment: &Attachment) -> Result<Vec<u8>> {
        let limit = attachment.size.saturating_add(1);
        let bytes = self
            .workspace
            .fs()
            .read_bytes(&attachment.stored_path, limit)
            .await?;
        if bytes.len() as u64 != attachment.size || sha256_hex(&bytes) != attachment.sha256 {
            return Err(WorkspaceError::AttachmentCorrupt {
                path: attachment.stored_path.clone(),
            });
        }
        Ok(bytes)
    }

    /// Lê o anexo como texto.
    pub async fn load_text(&self, attachment: &Attachment) -> Result<String> {
        let bytes = self.load(attachment).await?;
        String::from_utf8(bytes).map_err(|error| WorkspaceError::InvalidPath {
            path: attachment.stored_path.clone(),
            reason: format!("attachment is not valid UTF-8: {error}"),
        })
    }

    /// Recupera um anexo pelo identificador.
    pub async fn get(&self, id: &str) -> Result<Option<Attachment>> {
        let Some(digest) = id.strip_prefix("sha256:") else {
            return Ok(None);
        };
        let path = self.metadata_path(digest);
        if !self.workspace.fs().exists(&path).await? {
            return Ok(None);
        }
        let text = self
            .workspace
            .fs()
            .read_to_string(&path, 1024 * 1024)
            .await?;
        let attachment = serde_json::from_str(&text)?;
        Ok(Some(attachment))
    }

    /// Lista todos os anexos registrados.
    pub async fn list(&self) -> Result<Vec<Attachment>> {
        let root = Path::new(ATTACHMENTS_DIR).join(METADATA_DIR);
        if !self.workspace.fs().exists(&root).await? {
            return Ok(Vec::new());
        }
        let mut attachments = Vec::new();
        for path in self.workspace.fs().walk(&root, &[".git"])? {
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let text = self
                .workspace
                .fs()
                .read_to_string(&path, 1024 * 1024)
                .await?;
            match serde_json::from_str::<Attachment>(&text) {
                Ok(attachment) => attachments.push(attachment),
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "ignoring unreadable attachment metadata")
                }
            }
        }
        attachments.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(attachments)
    }

    /// Remove o alias, o objeto e os metadados do anexo.
    pub async fn remove(&self, attachment: &Attachment) -> Result<()> {
        if self.workspace.fs().exists(&attachment.stored_path).await? {
            self.workspace
                .fs()
                .remove_file(&attachment.stored_path)
                .await?;
        }
        let object = self.object_path(&attachment.sha256);
        if self.workspace.fs().exists(&object).await? {
            self.workspace.fs().remove_file(&object).await?;
        }
        let metadata = self.metadata_path(&attachment.sha256);
        if self.workspace.fs().exists(&metadata).await? {
            self.workspace.fs().remove_file(&metadata).await?;
        }
        Ok(())
    }

    /// Caminho absoluto do alias legível.
    pub fn absolute_path(&self, attachment: &Attachment) -> PathBuf {
        self.workspace.root().join(&attachment.stored_path)
    }

    /// Soma dos bytes de todos os anexos registrados.
    pub async fn total_bytes(&self) -> Result<u64> {
        let list = self.list().await?;
        Ok(list.iter().map(|item| item.size).sum())
    }

    /// Remove os anexos mais antigos até que o total em disco fique abaixo de `max_bytes`.
    pub async fn prune_oldest_if_over_quota(&self, max_bytes: u64) -> Result<usize> {
        let mut items = self.list().await?;
        let mut total: u64 = items.iter().map(|item| item.size).sum();
        if total <= max_bytes {
            return Ok(0);
        }
        items.sort_by(|left, right| left.created_at.cmp(&right.created_at));
        let mut removed = 0usize;
        for item in items {
            if total <= max_bytes {
                break;
            }
            self.remove(&item).await?;
            total = total.saturating_sub(item.size);
            removed += 1;
        }
        Ok(removed)
    }

    /// Renderiza anexos para o contexto do modelo respeitando o orçamento de tokens.
    ///
    /// Anexos de texto pequenos são incluídos na íntegra com numeração de linhas;
    /// anexos grandes recebem prévia (início + fim) e o caminho salvo para que o
    /// modelo possa inspecionar trechos com `read_file` ou `search_files`;
    /// anexos binários recebem metadados estruturados.
    pub async fn render_for_context(
        &self,
        attachments: &[Attachment],
        budget: &AttachmentBudget,
    ) -> Result<String> {
        if attachments.is_empty() {
            return Ok(String::new());
        }

        let mut sections = Vec::with_capacity(attachments.len());
        let mut remaining = budget.max_total_context_chars;

        for attachment in attachments {
            let path_display = attachment.stored_path.display();
            if !attachment.is_text {
                sections.push(format!(
                    "[Anexo binário: {} | mime: {} | tamanho: {} bytes | id: {} | path: {}]",
                    attachment.name, attachment.mime, attachment.size, attachment.id, path_display
                ));
                continue;
            }

            let Ok(text) = self.load_text(attachment).await else {
                sections.push(format!(
                    "[Anexo não-UTF8: {} | mime: {} | tamanho: {} bytes | path: {}]",
                    attachment.name, attachment.mime, attachment.size, path_display
                ));
                continue;
            };

            let total_chars = text.chars().count();
            let total_lines = text.lines().count().max(1);
            let header = format!(
                "[Anexo: {} | mime: {} | {} bytes | {} linhas | path: {}]",
                attachment.name, attachment.mime, attachment.size, total_lines, path_display
            );

            if total_chars <= budget.max_inline_chars && total_chars <= remaining {
                remaining = remaining.saturating_sub(total_chars);
                let numbered = text
                    .lines()
                    .enumerate()
                    .map(|(idx, line)| format!("{:>4} | {line}", idx + 1))
                    .collect::<Vec<_>>()
                    .join("\n");
                sections.push(format!("{header}\n{numbered}"));
            } else {
                let head_cap = budget.preview_head_chars.min(remaining);
                let tail_cap = budget
                    .preview_tail_chars
                    .min(remaining.saturating_sub(head_cap));
                if head_cap == 0 {
                    sections.push(format!(
                        "{header}\n(Conteúdo omitido por orçamento de contexto; use `read_file` em \"{}\" para ler.)",
                        path_display
                    ));
                    continue;
                }
                let chars: Vec<char> = text.chars().collect();
                let head: String = chars.iter().take(head_cap).collect();
                let tail: String = if tail_cap > 0 && chars.len() > head_cap {
                    chars
                        .iter()
                        .skip(chars.len().saturating_sub(tail_cap))
                        .collect()
                } else {
                    String::new()
                };
                remaining = remaining.saturating_sub(head_cap + tail_cap);
                if tail.is_empty() {
                    sections.push(format!(
                        "{header}\n{head}\n... [conteúdo truncado ({total_lines} linhas); use `read_file` ou `search_files` em \"{path_display}\" para inspecionar o restante]"
                    ));
                } else {
                    sections.push(format!(
                        "{header}\n{head}\n\n... [conteúdo intermediário omitido ({total_lines} linhas); use `read_file` ou `search_files` em \"{path_display}\" para inspecionar trechos] ...\n\n{tail}"
                    ));
                }
            }
        }

        Ok(sections.join("\n\n"))
    }

    /// Caminho do objeto imutável, relativo à raiz.
    fn object_path(&self, digest: &str) -> PathBuf {
        Path::new(ATTACHMENTS_DIR)
            .join(OBJECTS_DIR)
            .join(&digest[..2])
            .join(digest)
    }

    /// Caminho do alias legível, relativo à raiz.
    fn alias_path(&self, digest: &str, name: &str) -> PathBuf {
        Path::new(ATTACHMENTS_DIR)
            .join(ALIASES_DIR)
            .join(&digest[..2])
            .join(digest)
            .join(name)
    }

    /// Caminho dos metadados, relativo à raiz.
    fn metadata_path(&self, digest: &str) -> PathBuf {
        Path::new(ATTACHMENTS_DIR)
            .join(METADATA_DIR)
            .join(&digest[..2])
            .join(format!("{digest}.json"))
    }

    /// Grava os metadados do anexo.
    async fn write_metadata(&self, attachment: &Attachment) -> Result<()> {
        let path = self.metadata_path(&attachment.sha256);
        let json = serde_json::to_string_pretty(attachment)?;
        self.workspace.fs().write_text_atomic(&path, &json).await
    }
}

/// Calcula o hash SHA-256 hexadecimal de um conteúdo.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Detecta o MIME de um nome de arquivo pela extensão.
pub fn detect_mime(path: &Path) -> String {
    mime_guess::from_path(path)
        .first_raw()
        .unwrap_or(DEFAULT_MIME)
        .to_string()
}

/// Indica se um caminho deve ser tratado como texto.
pub fn is_text_path(path: &Path) -> bool {
    let mime = detect_mime(path);
    is_text_name(&path.to_string_lossy(), &mime)
}

/// Indica se um nome de arquivo, com o MIME detectado, é texto.
pub fn is_text_name(name: &str, mime: &str) -> bool {
    if mime.starts_with("text/") {
        return true;
    }
    if matches!(
        mime,
        "application/json"
            | "application/xml"
            | "application/javascript"
            | "application/x-yaml"
            | "application/yaml"
            | "application/sql"
            | "application/toml"
    ) {
        return true;
    }
    let extension = Path::new(name)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        extension.as_str(),
        "md" | "markdown"
            | "txt"
            | "text"
            | "rst"
            | "csv"
            | "tsv"
            | "json"
            | "jsonl"
            | "yaml"
            | "yml"
            | "toml"
            | "ini"
            | "cfg"
            | "conf"
            | "log"
            | "xml"
            | "html"
            | "htm"
            | "css"
            | "js"
            | "mjs"
            | "cjs"
            | "jsx"
            | "ts"
            | "tsx"
            | "rs"
            | "py"
            | "rb"
            | "go"
            | "java"
            | "kt"
            | "swift"
            | "c"
            | "h"
            | "cpp"
            | "hpp"
            | "cs"
            | "sh"
            | "bash"
            | "zsh"
            | "ps1"
            | "sql"
            | "svg"
    )
}

/// Converte um nome exibido em um nome de arquivo seguro em disco.
///
/// Remove separadores de caminho, caracteres de controle e caracteres que o
/// Windows recusa, e evita nomes reservados de dispositivos.
pub fn sanitize_file_name(value: &str) -> String {
    let leaf = match (value.rfind('/'), value.rfind('\\')) {
        (Some(slash), Some(backslash)) => &value[slash.max(backslash) + 1..],
        (Some(slash), None) => &value[slash + 1..],
        (None, Some(backslash)) => &value[backslash + 1..],
        (None, None) => value,
    };
    let mut clean = String::with_capacity(leaf.len());
    for character in leaf.chars() {
        if character.is_control() {
            continue;
        }
        if matches!(character, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
            clean.push('_');
        } else {
            clean.push(character);
        }
    }
    let clean = clean.trim().trim_end_matches(['.', ' ']).to_string();
    let clean = if is_windows_device_name(&clean) {
        format!("_{clean}")
    } else {
        clean
    };
    let clean = truncate_utf8(&clean, 255);
    let clean = clean.trim_end_matches(['.', ' ']).to_string();
    if clean.is_empty() || clean == "." || clean == ".." {
        "file".to_string()
    } else {
        clean
    }
}

/// Indica se o nome é reservado como dispositivo no Windows.
fn is_windows_device_name(value: &str) -> bool {
    let stem = value.split('.').next().unwrap_or_default();
    let stem = stem.trim_end_matches(['.', ' ']);
    matches!(
        stem.to_ascii_lowercase().as_str(),
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    )
}

/// Trunca um texto em no máximo `max_bytes` bytes UTF-8 válidos.
fn truncate_utf8(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_string()
}

//! Tool `present`: declara arquivos existentes como entregáveis finais.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use novidia_agent::{Tool, ToolContext, ToolError, ToolMetadata, ToolOutput};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::DeliverableError;

/// Nome da tool registrada.
pub const PRESENT_TOOL_NAME: &str = "present";

/// Arquivo declarado como entregável.
///
/// O conteúdo do arquivo não é copiado: o usuário abre o arquivo atual no
/// caminho registrado.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresentedFile {
    /// Caminho absoluto e canônico do arquivo entregue.
    pub path: PathBuf,
    /// Descrição opcional fornecida pelo modelo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Registro durável das entregas feitas pela tool `present`.
///
/// O registro é compartilhado entre o runtime e a tool registrada, de modo que
/// o host consiga listar o que foi entregue depois da chamada.
#[derive(Debug, Clone, Default)]
pub struct DeliveryStore {
    files: Arc<Mutex<Vec<PresentedFile>>>,
}

impl DeliveryStore {
    /// Cria um registro vazio.
    pub fn new() -> Self {
        Self::default()
    }

    /// Acrescenta arquivos entregues ao registro.
    pub fn record(&self, files: Vec<PresentedFile>) {
        let mut guard = self.files.lock().unwrap_or_else(|error| error.into_inner());
        guard.extend(files);
    }

    /// Lista os arquivos entregues, na ordem das chamadas.
    pub fn files(&self) -> Vec<PresentedFile> {
        let guard = self.files.lock().unwrap_or_else(|error| error.into_inner());
        guard.clone()
    }

    /// Quantidade de arquivos entregues.
    pub fn len(&self) -> usize {
        let guard = self.files.lock().unwrap_or_else(|error| error.into_inner());
        guard.len()
    }

    /// Indica se nenhum arquivo foi entregue.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Tool `present`.
///
/// Valida os caminhos contra a raiz do workspace, recusa diretórios e links
/// simbólicos finais e registra os arquivos entregues sem copiar o conteúdo.
pub struct PresentTool {
    root: PathBuf,
    max_files: usize,
    store: DeliveryStore,
}

impl PresentTool {
    /// Cria a tool.
    ///
    /// `max_files` limita quantos arquivos uma única chamada pode entregar e
    /// precisa ser maior que zero.
    pub fn new(
        root: impl Into<PathBuf>,
        max_files: usize,
        store: DeliveryStore,
    ) -> Result<Self, DeliverableError> {
        if max_files == 0 {
            return Err(DeliverableError::InvalidConfig(
                "a tool present exige max_files maior que zero".to_owned(),
            ));
        }
        Ok(Self {
            root: root.into(),
            max_files,
            store,
        })
    }

    /// Raiz usada para resolver caminhos relativos.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Limite de arquivos por chamada.
    pub fn max_files(&self) -> usize {
        self.max_files
    }

    /// Registro onde as entregas são gravadas.
    pub fn store(&self) -> &DeliveryStore {
        &self.store
    }

    /// Resolve e valida um caminho declarado pelo modelo.
    fn resolve(&self, path: &str) -> Result<PathBuf, DeliverableError> {
        let candidate = Path::new(path);
        let joined = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            self.root.join(candidate)
        };
        let metadata = std::fs::symlink_metadata(&joined).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => DeliverableError::FileNotFound(path.to_owned()),
            std::io::ErrorKind::PermissionDenied => {
                DeliverableError::PermissionDenied(path.to_owned())
            }
            _ => DeliverableError::Io(error),
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(DeliverableError::NotARegularFile(path.to_owned()));
        }
        std::fs::canonicalize(&joined).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => DeliverableError::FileNotFound(path.to_owned()),
            std::io::ErrorKind::PermissionDenied => {
                DeliverableError::PermissionDenied(path.to_owned())
            }
            _ => DeliverableError::Io(error),
        })
    }
}

#[async_trait]
impl Tool for PresentTool {
    fn name(&self) -> &str {
        PRESENT_TOOL_NAME
    }

    fn description(&self) -> &str {
        "Declara arquivos existentes como entregáveis finais para o usuário. \
         Os hosts podem exibir os arquivos entregues apenas depois do fim do turno, \
         então chame a tool quando os arquivos estiverem prontos. \
         Se o usuário precisar revisar os arquivos antes, por exemplo antes de uma \
         tool que espera a resposta dele, cite os links na mensagem. \
         Use quando o usuário precisar de um arquivo separado, especialmente \
         documentos, planilhas e apresentações; prefira a resposta final quando \
         ela for suficiente. O usuário abre os arquivos atuais; o conteúdo não é copiado."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["files"],
            "properties": {
                "files": {
                    "type": "array",
                    "minItems": 1,
                    "description": "Normalmente os 1 ou 2 entregáveis mais importantes; no máximo 4 por chamada.",
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "required": ["path"],
                        "properties": {
                            "path": {
                                "type": "string",
                                "minLength": 1,
                                "description": "Caminho de um arquivo regular existente. Caminhos relativos usam o diretório de trabalho do workspace."
                            },
                            "description": {
                                "type": "string",
                                "description": "Descrição breve do arquivo para o usuário."
                            }
                        }
                    }
                }
            }
        })
    }

    async fn execute(
        &self,
        arguments: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        if context.is_cancelled() {
            return Err(cancelled());
        }
        let entries = arguments
            .get("files")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid_args("a tool present exige o campo \"files\" com uma lista"))?;
        if entries.is_empty() || entries.len() > self.max_files {
            return Err(invalid_args(format!(
                "a tool present aceita de 1 a {} arquivos",
                self.max_files
            )));
        }

        let mut delivered = Vec::with_capacity(entries.len());
        for entry in entries {
            let path = entry.get("path").and_then(Value::as_str).ok_or_else(|| {
                invalid_args("cada arquivo da tool present exige o campo \"path\"")
            })?;
            if path.trim().is_empty() {
                return Err(invalid_args(
                    "a tool present exige um caminho de arquivo não vazio",
                ));
            }
            let description = match entry.get("description") {
                None | Some(Value::Null) => None,
                Some(Value::String(text)) => Some(text.clone()),
                Some(_) => {
                    return Err(invalid_args(
                        "o campo \"description\" da tool present precisa ser texto",
                    ));
                }
            };
            let resolved = self.resolve(path).map_err(tool_error)?;
            delivered.push(PresentedFile {
                path: resolved,
                description,
            });
        }

        self.store.record(delivered.clone());
        let lines: Vec<String> = delivered
            .iter()
            .map(|file| format!("Arquivo entregue: {}", file.path.display()))
            .collect();
        let mut metadata = ToolMetadata::new();
        metadata.insert(
            "files".to_owned(),
            serde_json::to_value(&delivered).unwrap_or(Value::Null),
        );
        metadata.insert("count".to_owned(), json!(delivered.len()));
        Ok(ToolOutput::text(lines.join("\n")).with_metadata(metadata))
    }
}

/// Converte um erro do crate em erro de tool com código estável.
fn tool_error(error: DeliverableError) -> ToolError {
    let mut metadata = ToolMetadata::new();
    metadata.insert("code".to_owned(), json!(error.code()));
    ToolError::new(error.to_string()).with_metadata(metadata)
}

/// Erro de argumentos inválidos.
fn invalid_args(reason: impl Into<String>) -> ToolError {
    let mut metadata = ToolMetadata::new();
    metadata.insert("code".to_owned(), json!("INVALID_ARGS"));
    ToolError::new(reason.into()).with_metadata(metadata)
}

/// Erro de execução cancelada.
fn cancelled() -> ToolError {
    let mut metadata = ToolMetadata::new();
    metadata.insert("code".to_owned(), json!("CANCELLED"));
    ToolError::new("a execução da tool foi cancelada").with_metadata(metadata)
}

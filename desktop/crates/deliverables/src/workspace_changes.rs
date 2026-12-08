//! Tool `workspace_changes`: relatório das mudanças do workspace.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use novidia_agent::{Tool, ToolContext, ToolError, ToolMetadata, ToolOutput};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::process::Command;

use crate::error::DeliverableError;

/// Nome da tool registrada.
pub const WORKSPACE_CHANGES_TOOL_NAME: &str = "workspace_changes";

/// Estado de um arquivo dentro do relatório de mudanças.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeStatus {
    /// Arquivo adicionado.
    Added,
    /// Arquivo modificado.
    Modified,
    /// Arquivo removido.
    Deleted,
    /// Arquivo renomeado ou copiado.
    Renamed,
    /// Arquivo ainda não rastreado pelo git.
    Untracked,
    /// Conflito de merge.
    Conflicted,
}

impl ChangeStatus {
    /// Rótulo curto, em português, usado no texto entregue ao modelo.
    pub fn label(self) -> &'static str {
        match self {
            Self::Added => "adicionado",
            Self::Modified => "modificado",
            Self::Deleted => "removido",
            Self::Renamed => "renomeado",
            Self::Untracked => "não rastreado",
            Self::Conflicted => "em conflito",
        }
    }
}

/// Um arquivo alterado dentro do workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceChangedFile {
    /// Caminho relativo à raiz do workspace.
    pub path: PathBuf,
    /// Caminho relativo com separadores `/`, usado para ordenar e exibir.
    pub display: String,
    /// Estado do arquivo no workspace.
    pub status: ChangeStatus,
    /// Linhas adicionadas, quando o git consegue contabilizá-las.
    pub added: usize,
    /// Linhas removidas, quando o git consegue contabilizá-las.
    pub deleted: usize,
}

/// Relatório das mudanças de um workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceChangeReport {
    /// Raiz do workspace examinado.
    pub root: PathBuf,
    /// Arquivos alterados, ordenados por caminho.
    pub files: Vec<WorkspaceChangedFile>,
    /// Quantidade total de arquivos alterados, antes de qualquer limite.
    pub total: usize,
    /// Linhas adicionadas no conjunto de arquivos alterados.
    pub added: usize,
    /// Linhas removidas no conjunto de arquivos alterados.
    pub deleted: usize,
    /// Resumo textual do `git diff --stat`, quando disponível.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stat_summary: Option<String>,
}

/// Provedor das mudanças do workspace.
///
/// O runtime pode trocar a implementação padrão (git) por outra que know o
/// estado real do workspace do agente.
#[async_trait]
pub trait WorkspaceChangeProvider: Send + Sync {
    /// Lista as mudanças de `root`.
    async fn changes(&self, root: &Path) -> Result<WorkspaceChangeReport, DeliverableError>;
}

/// Provedor padrão, baseado em `git status --porcelain` e `git diff`.
///
/// Os caminhos são relativos à raiz informada e as contagens de linhas vêm do
/// `git diff --numstat` (versão legível por máquina do mesmo diff cuja saída
/// agregada vem de `git diff --stat`).
pub struct GitWorkspaceChangeProvider {
    executable: PathBuf,
    timeout: Duration,
}

impl Default for GitWorkspaceChangeProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl GitWorkspaceChangeProvider {
    /// Cria o provedor usando o executável `git` do `PATH`.
    pub fn new() -> Self {
        Self {
            executable: PathBuf::from("git"),
            timeout: Duration::from_secs(10),
        }
    }

    /// Cria o provedor com um executável específico.
    pub fn with_executable(executable: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
            timeout: Duration::from_secs(10),
        }
    }

    /// Define o tempo limite de cada comando git.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Executa um comando git dentro de `root`.
    async fn run(&self, root: &Path, args: &[&str]) -> Result<String, DeliverableError> {
        let mut command = Command::new(&self.executable);
        command
            .args(args)
            .current_dir(root)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let execution = command.output();
        let output = match tokio::time::timeout(self.timeout, execution).await {
            Ok(result) => {
                result.map_err(|error| DeliverableError::GitUnavailable(error.to_string()))?
            }
            Err(_) => {
                return Err(DeliverableError::GitUnavailable(format!(
                    "o comando git {} excedeu o tempo limite",
                    args.join(" ")
                )));
            }
        };
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            if stderr.contains("not a git repository") {
                return Err(DeliverableError::GitUnavailable(format!(
                    "{} não está dentro de um repositório git",
                    root.display()
                )));
            }
            return Err(DeliverableError::GitCommand(format!(
                "git {}: {}",
                args.join(" "),
                stderr
            )));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

#[async_trait]
impl WorkspaceChangeProvider for GitWorkspaceChangeProvider {
    async fn changes(&self, root: &Path) -> Result<WorkspaceChangeReport, DeliverableError> {
        let status = self
            .run(
                root,
                &[
                    "-c",
                    "status.relativePaths=true",
                    "status",
                    "--porcelain=v1",
                    "-z",
                    "--untracked-files=all",
                ],
            )
            .await?;
        let tracked = self
            .run(root, &["diff", "--numstat", "--relative"])
            .await
            .unwrap_or_default();
        let staged = self
            .run(root, &["diff", "--cached", "--numstat", "--relative"])
            .await
            .unwrap_or_default();
        let stat = self
            .run(root, &["diff", "--stat"])
            .await
            .unwrap_or_default();
        let cached_stat = self
            .run(root, &["diff", "--cached", "--stat"])
            .await
            .unwrap_or_default();

        let mut counts: HashMap<String, (usize, usize)> = HashMap::new();
        for output in [tracked, staged] {
            for (path, added, deleted) in parse_numstat(&output) {
                let entry = counts.entry(path).or_insert((0, 0));
                entry.0 += added;
                entry.1 += deleted;
            }
        }

        let mut files = Vec::new();
        for (path, status) in parse_status(&status) {
            let display = to_posix(&path);
            let (added, deleted) = counts.get(&display).copied().unwrap_or((0, 0));
            files.push(WorkspaceChangedFile {
                path: PathBuf::from(&display),
                display,
                status,
                added,
                deleted,
            });
        }
        files.sort_by(|left, right| left.display.cmp(&right.display));

        let total = files.len();
        let added = files.iter().map(|file| file.added).sum();
        let deleted = files.iter().map(|file| file.deleted).sum();
        let stat_summary = [stat, cached_stat]
            .iter()
            .filter_map(|output| {
                output
                    .lines()
                    .last()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
            })
            .next_back()
            .map(str::to_owned);

        Ok(WorkspaceChangeReport {
            root: root.to_path_buf(),
            files,
            total,
            added,
            deleted,
            stat_summary,
        })
    }
}

/// Lê a saída de `git status --porcelain=v1 -z`.
fn parse_status(output: &str) -> Vec<(PathBuf, ChangeStatus)> {
    let mut fields = output.split('\0');
    let mut entries = Vec::new();
    while let Some(record) = fields.next() {
        if record.is_empty() {
            continue;
        }
        if record.len() < 4 {
            continue;
        }
        let bytes = record.as_bytes();
        let index = bytes[0] as char;
        let worktree = bytes[1] as char;
        let path = &record[3..];
        let status = match (index, worktree) {
            ('?', '?') => ChangeStatus::Untracked,
            ('R', _) | (_, 'R') => ChangeStatus::Renamed,
            ('C', _) | (_, 'C') => ChangeStatus::Added,
            ('U', _) | (_, 'U') => ChangeStatus::Conflicted,
            ('A', 'A') | ('D', 'D') => ChangeStatus::Conflicted,
            ('A', _) | (_, 'A') => ChangeStatus::Added,
            ('D', _) | (_, 'D') => ChangeStatus::Deleted,
            _ => ChangeStatus::Modified,
        };
        if matches!(index, 'R' | 'C') || matches!(worktree, 'R' | 'C') {
            // Renomeações e cópias guardam o caminho original no campo seguinte.
            let _ = fields.next();
        }
        entries.push((PathBuf::from(path), status));
    }
    entries
}

/// Lê a saída de `git diff --numstat`.
fn parse_numstat(output: &str) -> Vec<(String, usize, usize)> {
    let mut entries = Vec::new();
    for line in output.lines() {
        let mut fields = line.split('\t');
        let Some(added) = fields.next() else {
            continue;
        };
        let Some(deleted) = fields.next() else {
            continue;
        };
        let Some(path) = fields.next() else {
            continue;
        };
        if added == "-" || deleted == "-" {
            entries.push((path.to_owned(), 0, 0));
            continue;
        }
        let added = added.parse::<usize>().unwrap_or(0);
        let deleted = deleted.parse::<usize>().unwrap_or(0);
        entries.push((path.to_owned(), added, deleted));
    }
    entries
}

/// Converte um caminho em sua forma relativa com separadores `/`.
fn to_posix(path: &Path) -> String {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            Component::RootDir => Some(String::new()),
            _ => None,
        })
        .collect::<Vec<String>>()
        .join("/")
}

/// Tool `workspace_changes`: entrega ao modelo o relatório das mudanças.
pub struct WorkspaceChangesTool {
    root: PathBuf,
    provider: Arc<dyn WorkspaceChangeProvider>,
    max_files: usize,
}

impl WorkspaceChangesTool {
    /// Cria a tool.
    pub fn new(
        root: impl Into<PathBuf>,
        provider: Arc<dyn WorkspaceChangeProvider>,
        max_files: usize,
    ) -> Self {
        Self {
            root: root.into(),
            provider,
            max_files,
        }
    }

    /// Raiz do workspace examinado.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Limite de arquivos listados no relatório.
    pub fn max_files(&self) -> usize {
        self.max_files
    }

    /// Converte o argumento opcional `path` em um filtro relativo.
    fn scope(arguments: &Value) -> Result<Option<PathBuf>, ToolError> {
        let Some(value) = arguments.get("path") else {
            return Ok(None);
        };
        if value.is_null() {
            return Ok(None);
        }
        let text = value.as_str().ok_or_else(|| {
            invalid_args("o campo \"path\" da tool workspace_changes precisa ser texto")
        })?;
        if text.trim().is_empty() {
            return Ok(None);
        }
        let candidate = Path::new(text);
        if candidate.is_absolute() {
            return Err(invalid_args(
                "o campo \"path\" da tool workspace_changes precisa ser relativo à raiz do workspace",
            ));
        }
        if candidate
            .components()
            .any(|component| matches!(component, Component::ParentDir))
        {
            return Err(invalid_args(
                "o campo \"path\" da tool workspace_changes não pode sair da raiz do workspace",
            ));
        }
        Ok(Some(candidate.to_path_buf()))
    }
}

#[async_trait]
impl Tool for WorkspaceChangesTool {
    fn name(&self) -> &str {
        WORKSPACE_CHANGES_TOOL_NAME
    }

    fn description(&self) -> &str {
        "Relata as mudanças feitas no workspace: arquivos modificados, adicionados, \
         removidos ou ainda não rastreados, com as contagens de linhas. \
         Use para conferir o que foi alterado antes de apresentar o resultado ao usuário."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Caminho relativo para restringir o relatório a uma parte do workspace."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Quantidade máxima de arquivos listados no relatório."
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
            let mut metadata = ToolMetadata::new();
            metadata.insert("code".to_owned(), json!("CANCELLED"));
            return Err(ToolError::new("a execução da tool foi cancelada").with_metadata(metadata));
        }
        let scope = Self::scope(&arguments)?;
        let limit = match arguments.get("limit") {
            None | Some(Value::Null) => self.max_files,
            Some(value) => {
                let requested = value.as_u64().ok_or_else(|| {
                    invalid_args(
                        "o campo \"limit\" da tool workspace_changes precisa ser um inteiro",
                    )
                })?;
                if requested == 0 {
                    return Err(invalid_args(
                        "o campo \"limit\" da tool workspace_changes precisa ser maior que zero",
                    ));
                }
                usize::try_from(requested)
                    .unwrap_or(self.max_files)
                    .min(self.max_files)
            }
        };

        let mut report = self.provider.changes(&self.root).await.map_err(|error| {
            let mut metadata = ToolMetadata::new();
            metadata.insert("code".to_owned(), json!(error.code()));
            ToolError::new(error.to_string()).with_metadata(metadata)
        })?;

        if let Some(scope) = scope.as_ref() {
            report.files.retain(|file| file.path.starts_with(scope));
        }
        report.total = report.files.len();
        report.added = report.files.iter().map(|file| file.added).sum();
        report.deleted = report.files.iter().map(|file| file.deleted).sum();
        let omitted = report.total.saturating_sub(limit);
        report.files.truncate(limit);

        let mut lines = vec![format!(
            "Alterações no workspace ({} arquivo(s){}):",
            report.files.len(),
            if omitted > 0 {
                format!(", {omitted} omitido(s) pelo limite")
            } else {
                String::new()
            }
        )];
        for file in &report.files {
            let counts = if file.added > 0 || file.deleted > 0 {
                format!(" (+{} -{})", file.added, file.deleted)
            } else {
                String::new()
            };
            lines.push(format!(
                "- {} — {}{}",
                file.display,
                file.status.label(),
                counts
            ));
        }
        if report.files.is_empty() {
            lines.push("Nenhuma alteração encontrada.".to_owned());
        }

        let mut metadata = ToolMetadata::new();
        metadata.insert(
            "report".to_owned(),
            serde_json::to_value(&report).unwrap_or(Value::Null),
        );
        Ok(ToolOutput::text(lines.join("\n")).with_metadata(metadata))
    }
}

/// Erro de argumentos inválidos.
fn invalid_args(reason: impl Into<String>) -> ToolError {
    let mut metadata = ToolMetadata::new();
    metadata.insert("code".to_owned(), json!("INVALID_ARGS"));
    ToolError::new(reason.into()).with_metadata(metadata)
}

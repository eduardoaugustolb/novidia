//! Instruções do agente lidas de arquivos do workspace.
//!
//! O harness original (`agent-instructions`) caminha do diretório de trabalho
//! até a raiz do projeto e lê, em cada diretório, `AGENTS.md`, `CLAUDE.md` e as
//! variantes locais (`AGENTS.local.md`, `CLAUDE.local.md`). Arquivos com
//! conteúdo idêntico (ignorando espaços nas bordas) no mesmo diretório são
//! colapsados em um só.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::error::ContextError;

/// Configuração da descoberta e leitura dos arquivos de instrução.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstructionConfig {
    /// Marcadores que identificam a raiz do projeto (nomes de diretório).
    pub project_root_markers: Vec<String>,
    /// Candidatos base, por diretório, em ordem de precedência.
    pub instruction_file_candidates: Vec<String>,
    /// Candidatos locais (overlay), por diretório, carregados após os base.
    pub local_instruction_file_candidates: Vec<String>,
    /// Máximo de bytes lidos de um único arquivo; arquivos maiores são ignorados.
    pub max_source_bytes: usize,
    /// Orçamento total de bytes de conteúdo aceitos das instruções.
    ///
    /// O orçamento conta o conteúdo lido dos arquivos, não o texto final
    /// renderizado (que inclui os cabeçalhos `Instructions from: ...`).
    pub max_total_bytes: usize,
}

impl Default for InstructionConfig {
    fn default() -> Self {
        Self {
            project_root_markers: vec![".git".to_owned()],
            instruction_file_candidates: vec!["AGENTS.md".to_owned(), "CLAUDE.md".to_owned()],
            local_instruction_file_candidates: vec![
                "AGENTS.local.md".to_owned(),
                "CLAUDE.local.md".to_owned(),
            ],
            max_source_bytes: 1_048_576,
            max_total_bytes: 65_536,
        }
    }
}

/// Um arquivo de instrução carregado do disco.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedInstruction {
    /// Caminho absoluto do arquivo.
    pub path: PathBuf,
    /// Caminho relativo à raiz do projeto, como visto pelo modelo.
    pub display_path: String,
    /// Conteúdo UTF-8 do arquivo.
    pub content: String,
    /// Indica que o conteúdo foi cortado pelo orçamento total.
    pub truncated: bool,
}

/// Procura a raiz do projeto subindo a árvore de diretórios.
///
/// A busca para no primeiro diretório que contenha qualquer marcador; quando
/// nenhum marcador existe, o próprio diretório de trabalho é a raiz.
pub async fn find_project_root(start: &Path, markers: &[String]) -> Result<PathBuf, ContextError> {
    let mut current = start.to_path_buf();
    loop {
        for marker in markers {
            let candidate = current.join(marker);
            if tokio::fs::try_exists(&candidate)
                .await
                .map_err(|source| ContextError::io(&candidate, source))?
            {
                return Ok(current);
            }
        }
        match current.parent() {
            Some(parent) if parent != current => current = parent.to_path_buf(),
            _ => return Ok(start.to_path_buf()),
        }
    }
}

/// Constrói a cadeia de diretórios da raiz do projeto até o diretório de
/// trabalho, inclusiva.
#[must_use]
pub fn ancestor_chain(root: &Path, cwd: &Path) -> Vec<PathBuf> {
    let mut chain = Vec::new();
    let mut current = cwd.to_path_buf();
    loop {
        chain.push(current.clone());
        if current == root {
            break;
        }
        match current.parent() {
            Some(parent) if parent != current => current = parent.to_path_buf(),
            _ => {
                chain.push(root.to_path_buf());
                break;
            }
        }
    }
    chain.reverse();
    chain
}

/// Caminho relativo à raiz, com separadores `/` (estilo do harness original).
fn display_path(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let mut parts = Vec::new();
    for component in relative.components() {
        parts.push(component.as_os_str().to_string_lossy().into_owned());
    }
    parts.join("/")
}

/// Lê um arquivo de instrução respeitando o limite por arquivo.
async fn read_bounded(
    path: &Path,
    max_source_bytes: usize,
) -> Result<Option<String>, ContextError> {
    let metadata = match tokio::fs::metadata(path).await {
        Ok(metadata) => metadata,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(ContextError::io(path, source)),
    };
    if !metadata.is_file() || metadata.len() > max_source_bytes as u64 {
        return Ok(None);
    }
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|source| ContextError::io(path, source))?;
    if bytes.len() > max_source_bytes {
        return Ok(None);
    }
    let content = String::from_utf8(bytes).map_err(|_| ContextError::InvalidUtf8 {
        path: path.to_path_buf(),
    })?;
    Ok(Some(content))
}

/// Trunca `content` para caber em `max_bytes`, sem cortar um caractere UTF-8.
fn truncate_utf8(content: &str, max_bytes: usize) -> String {
    if content.len() <= max_bytes {
        return content.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !content.is_char_boundary(end) {
        end -= 1;
    }
    content[..end].to_owned()
}

/// Descobre e lê os arquivos de instrução do workspace.
///
/// Os arquivos são devolvidos do mais amplo para o mais específico (raiz do
/// projeto até o diretório de trabalho), preservando a ordem de precedência
/// dos candidatos dentro de cada diretório.
pub async fn load_instructions(
    workspace: &Path,
    config: &InstructionConfig,
) -> Result<Vec<LoadedInstruction>, ContextError> {
    let root = find_project_root(workspace, &config.project_root_markers).await?;
    let chain = ancestor_chain(&root, workspace);
    let mut loaded: Vec<LoadedInstruction> = Vec::new();

    for directory in chain {
        let mut seen_in_directory: HashSet<String> = HashSet::new();
        let candidates = config
            .instruction_file_candidates
            .iter()
            .chain(config.local_instruction_file_candidates.iter());

        for candidate in candidates {
            let path = directory.join(candidate);
            let Some(content) = read_bounded(&path, config.max_source_bytes).await? else {
                continue;
            };
            let digest = content.trim().to_owned();
            if !seen_in_directory.insert(digest) {
                continue;
            }
            loaded.push(LoadedInstruction {
                display_path: display_path(&root, &path),
                path,
                content,
                truncated: false,
            });
        }
    }

    Ok(loaded)
}

/// Aplica o orçamento total de bytes às instruções carregadas.
///
/// Arquivos posteriores ao limite são omitidos; o arquivo que estoura o
/// orçamento é truncado e marcado com `truncated`.
pub fn apply_budget(
    instructions: Vec<LoadedInstruction>,
    max_total_bytes: usize,
) -> Vec<LoadedInstruction> {
    let mut used = 0usize;
    let mut kept: Vec<LoadedInstruction> = Vec::new();

    for mut instruction in instructions {
        if used >= max_total_bytes {
            break;
        }
        let remaining = max_total_bytes - used;
        if instruction.content.len() <= remaining {
            used += instruction.content.len();
            kept.push(instruction);
            continue;
        }
        instruction.content = truncate_utf8(&instruction.content, remaining);
        instruction.truncated = true;
        kept.push(instruction);
        break;
    }

    kept
}

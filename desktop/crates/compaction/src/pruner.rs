//! Poda determinística de resultados de ferramentas grandes no contexto.
//!
//! A poda é feita sem modelo: o conteúdo textual de um resultado de
//! ferramenta que ultrapassa o orçamento configurado é substituído por um
//! marcador, preservando o início e o fim do conteúdo original. A mesma
//!semântica do pacote `compaction-tool-result-pruner` do harness original,
//!adaptada ao vocabulário de [`novidia_team::context::ContextItem`].

use novidia_team::context::{ContextItem, ContextItemKind};
use serde_json::Value;
use thiserror::Error;

/// Marcador que substitui o trecho removido de um resultado de ferramenta.
pub const PRUNE_MARKER: &str = "\n\n[... conteúdo podado ...]\n\n";

/// Erros de configuração da poda.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum PruneConfigError {
    /// O orçamento total deve ser maior que zero.
    #[error("threshold_chars deve ser maior que zero")]
    NonPositiveThreshold(usize),
    /// O orçamento emitido (início + marcador + fim) não cabe no total.
    #[error("head_chars + tail_chars + marcador ({emitted}) excede threshold_chars ({threshold})")]
    BudgetTooLarge {
        /// Tamanho emitido após a poda.
        emitted: usize,
        /// Orçamento total configurado.
        threshold: usize,
    },
}

/// Política de caracteres usada pela poda.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResultPruneConfig {
    /// Poda quando o texto ultrapassa esta quantidade de caracteres.
    pub threshold_chars: usize,
    /// Quantidade de caracteres iniciais preservados.
    pub head_chars: usize,
    /// Quantidade de caracteres finais preservados.
    pub tail_chars: usize,
    /// Quantidade de resultados de ferramenta mais recentes que ficam
    /// intocados. Zero poda todos os resultados grandes, como no original.
    pub keep_recent_results: usize,
}

impl Default for ToolResultPruneConfig {
    fn default() -> Self {
        Self {
            threshold_chars: 8192,
            head_chars: 4096,
            tail_chars: 1024,
            keep_recent_results: 0,
        }
    }
}

impl ToolResultPruneConfig {
    /// Valida os orçamentos de caracteres.
    pub fn validate(&self) -> Result<(), PruneConfigError> {
        if self.threshold_chars == 0 {
            return Err(PruneConfigError::NonPositiveThreshold(self.threshold_chars));
        }
        let emitted = self.head_chars + self.tail_chars + PRUNE_MARKER.chars().count();
        if emitted > self.threshold_chars {
            return Err(PruneConfigError::BudgetTooLarge {
                emitted,
                threshold: self.threshold_chars,
            });
        }
        Ok(())
    }
}

/// Registro de um resultado de ferramenta que foi podado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrunedItem {
    /// Posição do item na lista original.
    pub index: usize,
    /// Rótulo do item podado, quando existe.
    pub label: Option<String>,
    /// Tamanho textual antes da poda, em caracteres.
    pub chars_before: usize,
    /// Tamanho textual depois da poda, em caracteres.
    pub chars_after: usize,
    /// Bytes (UTF-8) economizados pela poda.
    pub bytes_saved: usize,
}

/// Resultado agregado de uma passada de poda.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PruneReport {
    /// Itens podados, na ordem original da lista.
    pub pruned: Vec<PrunedItem>,
    /// Total de caracteres removidos.
    pub chars_saved: usize,
    /// Total de bytes (UTF-8) economizados.
    pub bytes_saved: usize,
}

/// Poda resultados de ferramenta grandes do contexto do modelo.
#[derive(Debug, Clone, Default)]
pub struct ToolResultPruner {
    config: ToolResultPruneConfig,
}

impl ToolResultPruner {
    /// Cria um podador com a política informada.
    pub fn new(config: ToolResultPruneConfig) -> Result<Self, PruneConfigError> {
        config.validate()?;
        Ok(Self { config })
    }

    /// Cria um podador com a política padrão.
    #[must_use]
    pub fn with_defaults() -> Self {
        Self::default()
    }

    /// Política em uso.
    #[must_use]
    pub fn config(&self) -> &ToolResultPruneConfig {
        &self.config
    }

    /// Indica se o item representa um resultado de ferramenta.
    ///
    /// Itens de tipo [`ContextItemKind::Tool`] são resultados de ferramenta,
    /// exceto quando os metadados marcam o item como definição de ferramenta
    /// (`{"tool_definition": true}`), que nunca é podada.
    #[must_use]
    pub fn is_tool_result(item: &ContextItem) -> bool {
        if item.kind != ContextItemKind::Tool {
            return false;
        }
        !matches!(
            item.metadata
                .as_ref()
                .and_then(|metadata| metadata.get("tool_definition"))
                .and_then(Value::as_bool),
            Some(true)
        )
    }

    /// Calcula o conteúdo podado de um texto.
    ///
    /// Devolve `None` quando o texto já cabe no orçamento.
    #[must_use]
    pub fn prune_content(&self, content: &str) -> Option<String> {
        let chars: Vec<char> = content.chars().collect();
        if chars.len() <= self.config.threshold_chars {
            return None;
        }
        let head: String = chars.iter().take(self.config.head_chars).collect();
        let tail: String = chars
            .iter()
            .skip(chars.len().saturating_sub(self.config.tail_chars))
            .collect();
        Some(format!("{head}{PRUNE_MARKER}{tail}"))
    }

    /// Poda, no lugar, os resultados de ferramenta grandes da lista.
    ///
    /// A lista é percorrida uma única vez; itens que não são resultados de
    /// ferramenta — inclusive as mensagens do usuário — permanecem intactos.
    #[allow(clippy::ptr_arg)] // A assinatura com `Vec` é parte da API pública do crate.
    pub fn prune(&self, items: &mut Vec<ContextItem>) -> PruneReport {
        let mut report = PruneReport::default();

        let candidates: Vec<usize> = items
            .iter()
            .enumerate()
            .filter(|(_, item)| Self::is_tool_result(item))
            .map(|(index, _)| index)
            .collect();
        let protected = self.config.keep_recent_results.min(candidates.len());
        let prunable = &candidates[..candidates.len() - protected];

        for &index in prunable {
            let Some(pruned) = self.prune_content(&items[index].content) else {
                continue;
            };
            let chars_before = items[index].content.chars().count();
            let chars_after = pruned.chars().count();
            let bytes_saved = items[index].content.len() - pruned.len();
            let label = items[index].label.clone();

            items[index].content = pruned;
            mark_pruned(&mut items[index], chars_before);

            report.pruned.push(PrunedItem {
                index,
                label,
                chars_before,
                chars_after,
                bytes_saved,
            });
            report.chars_saved += chars_before.saturating_sub(chars_after);
            report.bytes_saved += bytes_saved;
        }

        report
    }
}

/// Registra nos metadados do item que ele foi podado.
fn mark_pruned(item: &mut ContextItem, chars_before: usize) {
    let mut metadata = item
        .metadata
        .take()
        .unwrap_or_else(|| Value::Object(Default::default()));
    if let Value::Object(map) = &mut metadata {
        map.insert("pruned".to_owned(), Value::Bool(true));
        map.insert("chars_before".to_owned(), Value::from(chars_before));
    }
    item.metadata = Some(metadata);
}

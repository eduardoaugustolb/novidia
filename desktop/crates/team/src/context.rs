//! Montagem do contexto do modelo.
//!
//! O [`ContextBuilder`] reúne prompt de sistema, instruções do projeto,
//! histórico, skills e itens auxiliares, aplica um hook de compactação sobre o
//! histórico e respeita um orçamento de tokens, truncando ou descartando itens
//! conforme a prioridade declarada.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::error::TeamError;

/// Natureza de um item de contexto, usada para decidir o que é obrigatório e
/// qual item antigo pode ser descartado primeiro.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextItemKind {
    /// Prompt de sistema (sempre preservado, por ordem de prioridade).
    SystemPrompt,
    /// Instruções do projeto (AGENTS.md e afins).
    ProjectInstruction,
    /// Histórico de conversa / de ferramentas.
    History,
    /// Skill carregada no contexto.
    Skill,
    /// Resultado ou definição de ferramenta.
    Tool,
    /// Mensagem do usuário.
    User,
    /// Qualquer outro item.
    Other,
}

/// Um item do contexto do modelo.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ContextItem {
    /// Tipo do item.
    pub kind: ContextItemKind,
    /// Texto enviado ao modelo.
    pub content: String,
    /// Contagem de tokens (recalculada durante a montagem).
    #[serde(default)]
    pub tokens: usize,
    /// Prioridade: valores maiores sobrevivem antes no corte de orçamento.
    #[serde(default)]
    pub priority: i32,
    /// Rótulo estável usado nos relatórios de descarte (nome da skill, etc.).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Metadados livres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Value>,
}

impl ContextItem {
    /// Cria um item sem prioridade nem rótulo.
    #[must_use]
    pub fn new(kind: ContextItemKind, content: impl Into<String>) -> Self {
        Self {
            kind,
            content: content.into(),
            tokens: 0,
            priority: 0,
            label: None,
            metadata: None,
        }
    }

    /// Define a prioridade do item.
    #[must_use]
    pub fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    /// Define o rótulo do item.
    #[must_use]
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Define metadados do item.
    #[must_use]
    pub fn with_metadata(mut self, metadata: serde_json::Value) -> Self {
        self.metadata = Some(metadata);
        self
    }

    /// Rótulo legível para relatórios de descarte.
    #[must_use]
    pub fn display_label(&self) -> String {
        self.label.clone().unwrap_or_else(|| {
            let head: String = self.content.chars().take(32).collect();
            format!("{:?}:{}", self.kind, head.trim())
        })
    }
}

/// Skill carregada no contexto do modelo.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Skill {
    /// Nome da skill.
    pub name: String,
    /// Resumo de uma linha.
    #[serde(default)]
    pub description: String,
    /// Conteúdo completo da skill.
    #[serde(default)]
    pub content: String,
}

impl Skill {
    /// Cria uma skill com nome, descrição e conteúdo.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            content: content.into(),
        }
    }
}

/// Estratégia de contagem de tokens.
///
/// A implementação padrão é heurística; integrações com um tokenizador real
/// podem implementar o trait e injetá-lo no [`ContextBuilder`].
pub trait TokenCounter: Send + Sync {
    /// Conta os tokens de um texto.
    fn count(&self, text: &str) -> usize;
}

/// Contador heurístico: aproximadamente quatro caracteres por token.
#[derive(Clone, Copy, Debug, Default)]
pub struct HeuristicTokenCounter;

impl TokenCounter for HeuristicTokenCounter {
    fn count(&self, text: &str) -> usize {
        if text.is_empty() {
            0
        } else {
            // chars/4 subestima texto não-ASCII (acentos, CJK) em relação aos
            // tokenizers reais; bytes/5 compensa sem inflar o ASCII.
            text.chars().count().div_ceil(4).max(text.len().div_ceil(5))
        }
    }
}

/// Hook de compactação do histórico.
///
/// Recebe os itens de histórico na ordem original e devolve a versão
/// compactada (por exemplo, um resumo das mensagens antigas).
pub type CompactionHook = Arc<dyn Fn(&[ContextItem]) -> Vec<ContextItem> + Send + Sync>;

/// Contexto compilado e pronto para ser enviado ao modelo.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CompiledContext {
    /// Itens mantidos, na ordem original.
    pub items: Vec<ContextItem>,
    /// Total de tokens dos itens mantidos.
    pub total_tokens: usize,
    /// Informa se algum item foi truncado ou descartado.
    pub truncated: bool,
    /// Rótulos dos itens descartados.
    pub dropped: Vec<String>,
    /// Informa se o hook de compactação foi executado.
    pub compaction_applied: bool,
}

impl CompiledContext {
    /// Texto final concatenado dos itens mantidos.
    #[must_use]
    pub fn render(&self) -> String {
        self.items
            .iter()
            .map(|item| item.content.as_str())
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

/// Construtor do contexto do modelo.
pub struct ContextBuilder {
    max_tokens: usize,
    items: Vec<ContextItem>,
    counter: Arc<dyn TokenCounter>,
    compaction: Option<CompactionHook>,
}

impl ContextBuilder {
    /// Cria um construtor com o orçamento de tokens informado.
    #[must_use]
    pub fn new(max_tokens: usize) -> Self {
        Self {
            max_tokens,
            items: Vec::new(),
            counter: Arc::new(HeuristicTokenCounter),
            compaction: None,
        }
    }

    /// Troca a estratégia de contagem de tokens.
    #[must_use]
    pub fn with_token_counter(mut self, counter: Arc<dyn TokenCounter>) -> Self {
        self.counter = counter;
        self
    }

    /// Registra o hook de compactação do histórico.
    #[must_use]
    pub fn with_compaction_hook(mut self, hook: CompactionHook) -> Self {
        self.compaction = Some(hook);
        self
    }

    /// Define o prompt de sistema (obrigatório, preservado sempre).
    #[must_use]
    pub fn with_system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.push_item(
            ContextItem::new(ContextItemKind::SystemPrompt, prompt).with_priority(i32::MAX),
        );
        self
    }

    /// Acrescenta instruções do projeto (preservadas, por ordem de chegada).
    #[must_use]
    pub fn with_project_instructions(mut self, instructions: impl Into<String>) -> Self {
        self.push_item(ContextItem::new(
            ContextItemKind::ProjectInstruction,
            instructions,
        ));
        self
    }

    /// Acrescenta um item de histórico.
    #[must_use]
    pub fn with_history(mut self, role: impl Into<String>, content: impl Into<String>) -> Self {
        let role = role.into();
        let content = content.into();
        self.push_item(
            ContextItem::new(ContextItemKind::History, format!("{role}: {content}"))
                .with_label(format!("history:{role}")),
        );
        self
    }

    /// Acrescenta uma skill ao contexto.
    #[must_use]
    pub fn with_skill(mut self, skill: Skill) -> Self {
        let body = if skill.description.is_empty() {
            skill.content.clone()
        } else {
            format!(
                "# {}\n{}\n\n{}",
                skill.name, skill.description, skill.content
            )
        };
        self.push_item(
            ContextItem::new(ContextItemKind::Skill, body)
                .with_label(format!("skill:{}", skill.name)),
        );
        self
    }

    /// Acrescenta um item arbitrário.
    pub fn push_item(&mut self, item: ContextItem) {
        self.items.push(item);
    }

    /// Acrescenta um item arbitrário em estilo de construtor.
    #[must_use]
    pub fn with_item(mut self, item: ContextItem) -> Self {
        self.items.push(item);
        self
    }

    /// Itens atualmente registrados (antes da compactação).
    #[must_use]
    pub fn items(&self) -> &[ContextItem] {
        &self.items
    }

    /// Orçamento de tokens configurado.
    #[must_use]
    pub fn max_tokens(&self) -> usize {
        self.max_tokens
    }

    /// Monta o contexto final.
    ///
    /// Algorithm:
    /// 1. o hook de compactação (se houver) substitui o bloco de histórico;
    /// 2. prompt de sistema e instruções do projeto são obrigatórios — se
    ///    sozinhos estourar o orçamento, são truncados;
    /// 3. os demais itens são adicionados por prioridade (maior primeiro) e,
    ///    por fim, o histórico é preservado do mais recente para o mais antigo,
    ///    descartando as mensagens antigas que não couberem.
    pub fn build(&self) -> Result<CompiledContext, TeamError> {
        if self.max_tokens == 0 {
            return Err(TeamError::InvalidContext(
                "o limite de tokens do contexto deve ser maior que zero".into(),
            ));
        }

        let (mut items, compaction_applied) = self.apply_compaction();

        for item in &mut items {
            item.tokens = self.counter.count(&item.content);
        }

        let mut dropped: Vec<String> = Vec::new();
        let mut truncated = false;

        let is_mandatory = |item: &ContextItem| {
            matches!(
                item.kind,
                ContextItemKind::SystemPrompt | ContextItemKind::ProjectInstruction
            )
        };

        let mut mandatory_tokens = 0usize;
        for item in &items {
            if is_mandatory(item) {
                mandatory_tokens += item.tokens;
            }
        }

        if mandatory_tokens > self.max_tokens {
            truncated = true;
            self.shrink_mandatory(&mut items, &mut dropped);
            mandatory_tokens = items
                .iter()
                .filter(|item| is_mandatory(item))
                .map(|item| item.tokens)
                .sum();
        }

        let mut remaining = self.max_tokens.saturating_sub(mandatory_tokens);

        // Itens não-históricos entram por prioridade decrescente.
        let mut optional: Vec<usize> = items
            .iter()
            .enumerate()
            .filter(|(_, item)| !is_mandatory(item) && item.kind != ContextItemKind::History)
            .map(|(index, _)| index)
            .collect();
        optional.sort_by_key(|index| std::cmp::Reverse(items[*index].priority));

        let mut keep = vec![true; items.len()];
        for index in optional {
            let tokens = items[index].tokens;
            if tokens <= remaining {
                remaining -= tokens;
                continue;
            }
            if remaining == 0 {
                keep[index] = false;
                dropped.push(items[index].display_label());
                continue;
            }
            // Cabe parcialmente: trunca o conteúdo preservando o início.
            let truncated_text =
                truncate_to_tokens(&items[index].content, remaining, self.counter.as_ref());
            items[index].content = truncated_text;
            items[index].tokens = self.counter.count(&items[index].content);
            remaining = remaining.saturating_sub(items[index].tokens);
            truncated = true;
        }

        // O histórico é preservado do mais recente para o mais antigo.
        let history: Vec<usize> = items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.kind == ContextItemKind::History)
            .map(|(index, _)| index)
            .collect();
        let mut history_tokens: usize = history.iter().map(|index| items[*index].tokens).sum();
        let mut oldest = 0usize;
        // Descarta as mensagens mais antigas até o histórico caber; a última
        // mensagem sobrevivente é truncada em vez de descartada.
        while oldest + 1 < history.len() && history_tokens > remaining {
            let index = history[oldest];
            keep[index] = false;
            history_tokens -= items[index].tokens;
            dropped.push(items[index].display_label());
            oldest += 1;
        }
        if history_tokens > remaining {
            if let Some(index) = history.last() {
                if keep[*index] {
                    let budget = remaining;
                    let text =
                        truncate_to_tokens(&items[*index].content, budget, self.counter.as_ref());
                    items[*index].content = text;
                    items[*index].tokens = self.counter.count(&items[*index].content);
                    truncated = true;
                }
            }
        }

        let final_items: Vec<ContextItem> = items
            .into_iter()
            .zip(keep)
            .filter_map(|(item, keep)| if keep { Some(item) } else { None })
            .collect();
        let total_tokens = final_items.iter().map(|item| item.tokens).sum();

        Ok(CompiledContext {
            items: final_items,
            total_tokens,
            truncated,
            dropped,
            compaction_applied,
        })
    }

    fn apply_compaction(&self) -> (Vec<ContextItem>, bool) {
        let Some(hook) = &self.compaction else {
            return (self.items.clone(), false);
        };
        let history: Vec<ContextItem> = self
            .items
            .iter()
            .filter(|item| item.kind == ContextItemKind::History)
            .cloned()
            .collect();
        if history.is_empty() {
            return (self.items.clone(), false);
        }
        let compacted = hook(&history);
        let mut applied = false;
        let mut result: Vec<ContextItem> = Vec::with_capacity(self.items.len());
        let mut injected = false;
        for item in &self.items {
            if item.kind == ContextItemKind::History {
                if !injected {
                    result.extend(compacted.iter().cloned());
                    injected = true;
                    applied = true;
                }
            } else {
                result.push(item.clone());
            }
        }
        (result, applied)
    }

    fn shrink_mandatory(&self, items: &mut [ContextItem], dropped: &mut Vec<String>) {
        let mut total: usize = items
            .iter()
            .filter(|item| {
                matches!(
                    item.kind,
                    ContextItemKind::SystemPrompt | ContextItemKind::ProjectInstruction
                )
            })
            .map(|item| item.tokens)
            .sum();
        while total > self.max_tokens {
            // Trunca o item obrigatório mais longo; o prompt de sistema é o
            // último a ser cortado porque tem a maior prioridade.
            let mut target: Option<usize> = None;
            let mut target_tokens = 0usize;
            for (index, item) in items.iter().enumerate() {
                if !matches!(
                    item.kind,
                    ContextItemKind::SystemPrompt | ContextItemKind::ProjectInstruction
                ) {
                    continue;
                }
                if item.kind == ContextItemKind::SystemPrompt && target.is_some() {
                    continue;
                }
                if item.tokens > target_tokens {
                    target_tokens = item.tokens;
                    target = Some(index);
                }
            }
            let Some(index) = target else { break };
            let budget = self.max_tokens.saturating_sub(total - items[index].tokens);
            let text = truncate_to_tokens(&items[index].content, budget, self.counter.as_ref());
            let new_tokens = self.counter.count(&text);
            total = total - items[index].tokens + new_tokens;
            items[index].content = text;
            items[index].tokens = new_tokens;
            dropped.push(items[index].display_label());
            if new_tokens == items[index].tokens && items[index].tokens == 0 {
                break;
            }
        }
    }
}

/// Trunca `text` para caber em `max_tokens`, preservando o início.
fn truncate_to_tokens(text: &str, max_tokens: usize, counter: &dyn TokenCounter) -> String {
    if max_tokens == 0 {
        return String::new();
    }
    if counter.count(text) <= max_tokens {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut low = 0usize;
    let mut high = chars.len();
    while low < high {
        let mid = low + (high - low).div_ceil(2);
        let candidate: String = chars[..mid].iter().collect();
        if counter.count(&candidate) <= max_tokens {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    chars[..low].iter().collect()
}

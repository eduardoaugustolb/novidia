//! Detecção de repetição de tool calls e injeção do lembrete no contexto.
//!
//! Equivalente ao plugin `guard/repeat-tool-reminder` do harness original: o
//! guarda observa as chamadas de tool feitas pelo modelo, conta as repetições
//! consecutivas da mesma chamada (mesma tool, mesmos argumentos canônicos) e
//! devolve um lembrete quando a contagem atinge um limiar configurado.
//!
//! A cadeia é mantida por instância: o runtime deve criar uma instância por
//! agente, como o `WeakMap<Agent, Chain>` do original.

use std::collections::HashSet;

use novidia_team::guard::glob_match;
use serde_json::{Map, Value};
use thiserror::Error;

/// Erros de configuração do lembrete de repetição.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum GuardToolsError {
    /// Limiar menor que 2.
    #[error("limiar de repetição inválido: {0} (deve ser maior ou igual a 2)")]
    InvalidThreshold(u32),
    /// Limiar repetido na configuração.
    #[error("limiar de repetição duplicado: {0}")]
    DuplicateThreshold(u32),
    /// Limite de prévia de argumentos menor que 1.
    #[error("limite de prévia de argumentos inválido: {0} (deve ser maior ou igual a 1)")]
    InvalidPreviewChars(usize),
}

/// Configuração do lembrete de repetição.
///
/// A validação é feita de forma explícita (`Config::validate`), sem
/// substituições silenciosas: um limiar inválido é sempre um erro.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Contagem de repetições que dispara o primeiro lembrete (padrão: 3).
    pub threshold: u32,
    /// Contagens adicionais que disparam o lembrete detalhado (padrão: 5 e 8).
    ///
    /// Os limiares efetivos são a união de `threshold` e desta lista, em ordem
    /// crescente; o menor dispara o lembrete gentil e os demais, o detalhado.
    pub detailed_thresholds: Vec<u32>,
    /// Padrões de nome de tool a acompanhar; lista vazia acompanha todas.
    pub include: Vec<String>,
    /// Padrões de nome de tool nunca acompanhados.
    pub exclude: Vec<String>,
    /// Padrões de tool cujas chamadas bem-sucedidas encerram a cadeia sem contar.
    pub restart_count_after: Vec<String>,
    /// Máximo de caracteres dos argumentos citados no lembrete detalhado.
    pub arguments_preview_chars: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            threshold: 3,
            detailed_thresholds: vec![5, 8],
            include: Vec::new(),
            exclude: Vec::new(),
            restart_count_after: Vec::new(),
            arguments_preview_chars: 500,
        }
    }
}

impl Config {
    /// Define o limiar principal.
    #[must_use]
    pub fn with_threshold(mut self, threshold: u32) -> Self {
        self.threshold = threshold;
        self
    }

    /// Define os limiares do lembrete detalhado.
    #[must_use]
    pub fn with_detailed_thresholds(mut self, thresholds: impl IntoIterator<Item = u32>) -> Self {
        self.detailed_thresholds = thresholds.into_iter().collect();
        self
    }

    /// Define os padrões de tools acompanhadas.
    #[must_use]
    pub fn with_include<S: Into<String>>(mut self, patterns: impl IntoIterator<Item = S>) -> Self {
        self.include = patterns.into_iter().map(Into::into).collect();
        self
    }

    /// Define os padrões de tools ignoradas.
    #[must_use]
    pub fn with_exclude<S: Into<String>>(mut self, patterns: impl IntoIterator<Item = S>) -> Self {
        self.exclude = patterns.into_iter().map(Into::into).collect();
        self
    }

    /// Define os padrões de tools que encerram a cadeia sem contar.
    #[must_use]
    pub fn with_restart_count_after<S: Into<String>>(
        mut self,
        patterns: impl IntoIterator<Item = S>,
    ) -> Self {
        self.restart_count_after = patterns.into_iter().map(Into::into).collect();
        self
    }

    /// Define o limite de caracteres da prévia de argumentos.
    #[must_use]
    pub fn with_arguments_preview_chars(mut self, chars: usize) -> Self {
        self.arguments_preview_chars = chars;
        self
    }

    /// Valida a configuração, falhando alto em valores inválidos.
    pub fn validate(&self) -> Result<(), GuardToolsError> {
        let mut seen = HashSet::new();
        for threshold in
            std::iter::once(self.threshold).chain(self.detailed_thresholds.iter().copied())
        {
            if threshold < 2 {
                return Err(GuardToolsError::InvalidThreshold(threshold));
            }
            if !seen.insert(threshold) {
                return Err(GuardToolsError::DuplicateThreshold(threshold));
            }
        }
        if self.arguments_preview_chars < 1 {
            return Err(GuardToolsError::InvalidPreviewChars(
                self.arguments_preview_chars,
            ));
        }
        Ok(())
    }

    /// Limiares efetivos em ordem crescente.
    fn effective_thresholds(&self) -> Vec<u32> {
        let mut thresholds: Vec<u32> = std::iter::once(self.threshold)
            .chain(self.detailed_thresholds.iter().copied())
            .collect();
        thresholds.sort_unstable();
        thresholds.dedup();
        thresholds
    }
}

/// Tipo de lembrete emitido.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReminderKind {
    /// Primeiro limiar: lembrete genérico.
    Gentle,
    /// Limiares posteriores: lembrete com tool, contagem e argumentos.
    Detailed,
}

/// Lembrete pronto para ser injetado no contexto do modelo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reminder {
    /// Nome da tool repetida.
    pub tool_name: String,
    /// Contagem de chamadas consecutivas equivalentes.
    pub count: u32,
    /// Tipo do lembrete.
    pub kind: ReminderKind,
    /// Texto enviado ao modelo.
    pub text: String,
    /// Resumo curto para logs ou para a interface.
    pub summary: String,
    /// Argumentos canônicos citados no lembrete (truncados quando necessário).
    pub arguments_preview: String,
}

/// Lembrete gentil do primeiro limiar.
const GENTLE_REMINDER: &str = "Você está repetindo exatamente a mesma chamada de ferramenta com os \
mesmos argumentos. Analise com cuidado o resultado anterior antes de chamar novamente: se a \
tarefa não estiver concluída, tente outra abordagem ou argumentos diferentes em vez de repetir \
a chamada.";

/// Lembrete detalhado dos limiares posteriores.
fn detailed_reminder(tool_name: &str, count: u32, canonical_arguments: &str) -> String {
    format!(
        "Chamada de ferramenta repetida detectada:\n\
         - ferramenta: {tool_name}\n\
         - chamadas_consecutivas: {count}\n\
         - argumentos: {canonical_arguments}\n\
         As chamadas repetidas não estão produzindo progresso. Não chame esta ferramenta de novo \
         com exatamente estes argumentos. Inspecione o resultado mais recente e escolha outra \
         ação, outros argumentos, ou finalize a tarefa se já houver evidência suficiente."
    )
}

/// Cadeia de chamadas repetidas: identidade da última chamada e tamanho da sequência.
#[derive(Debug, Clone)]
struct Chain {
    key: String,
    count: u32,
}

/// Detecta repetições de tool calls e produz lembretes para o contexto.
///
/// A cadeia é local à instância: use uma instância por agente. O runtime
/// chama [`RepeatToolReminder::observe`] depois de cada execução de tool e
/// injeta o texto do lembrete no contexto antes do próximo turno do modelo.
#[derive(Debug, Clone)]
pub struct RepeatToolReminder {
    config: Config,
    thresholds: Vec<u32>,
    chain: Option<Chain>,
    argument_insensitive_tools: HashSet<String>,
}

impl RepeatToolReminder {
    /// Cria o guarda com a configuração validada.
    pub fn new(config: Config) -> Result<Self, GuardToolsError> {
        config.validate()?;
        let thresholds = config.effective_thresholds();
        Ok(Self {
            config,
            thresholds,
            chain: None,
            argument_insensitive_tools: HashSet::new(),
        })
    }

    /// Cria o guarda com a configuração padrão.
    ///
    /// A configuração padrão é válida por construção (limiares 3, 5 e 8 e
    /// prévia de 500 caracteres), portanto não há falha de validação.
    #[must_use]
    pub fn with_defaults() -> Self {
        let config = Config::default();
        let thresholds = config.effective_thresholds();
        Self {
            config,
            thresholds,
            chain: None,
            argument_insensitive_tools: HashSet::new(),
        }
    }

    /// Configuração efetiva do guarda.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Observa uma chamada de tool bem-sucedida e devolve o lembrete, quando houver.
    pub fn observe(&mut self, tool_name: &str, arguments: &Value) -> Option<Reminder> {
        self.observe_with_result(tool_name, arguments, true)
    }

    /// Observa uma chamada de tool e devolve o lembrete, quando houver.
    ///
    /// `succeeded` distingue chamadas bem-sucedidas das que falharam: uma
    /// tool de `restart_count_after` encerra a cadeia apenas quando a chamada
    /// foi bem-sucedida; uma chamada falha é contada como qualquer outra.
    pub fn observe_with_result(
        &mut self,
        tool_name: &str,
        arguments: &Value,
        succeeded: bool,
    ) -> Option<Reminder> {
        if succeeded && self.matches_any(&self.config.restart_count_after, tool_name) {
            self.chain = None;
            return None;
        }

        if !self.is_tracked(tool_name) {
            return None;
        }

        let canonical = canonicalize(arguments);
        let key = self.chain_key(tool_name, &canonical);
        let count = match &self.chain {
            Some(chain) if chain.key == key => chain.count + 1,
            _ => 1,
        };
        self.chain = Some(Chain { key, count });

        if !self.thresholds.contains(&count) {
            return None;
        }

        let gentle = count == self.thresholds[0];
        let preview = preview_arguments(&canonical, self.config.arguments_preview_chars);
        let (kind, text) = if gentle {
            (ReminderKind::Gentle, GENTLE_REMINDER.to_owned())
        } else {
            (
                ReminderKind::Detailed,
                detailed_reminder(tool_name, count, &preview),
            )
        };

        Some(Reminder {
            tool_name: tool_name.to_owned(),
            count,
            kind,
            text,
            summary: format!("{tool_name} × {count}"),
            arguments_preview: preview,
        })
    }

    /// Encerra a cadeia: a próxima chamada começa uma contagem nova.
    ///
    /// Use quando o contexto mudar por intervenção do usuário, como no
    /// `agent/pre-step` do harness original.
    pub fn reset(&mut self) {
        self.chain = None;
    }

    /// Marca uma tool como remembered: suas repetições contam mesmo quando os
    /// argumentos mudam.
    ///
    /// Indicado para tools com efeitos colaterais, em que repetir a mesma
    /// tool com payloads diferentes também representa um loop.
    pub fn remember(&mut self, tool_name: &str) {
        self.argument_insensitive_tools.insert(tool_name.to_owned());
    }

    /// Remove uma tool do conjunto de tools remembered.
    pub fn forget(&mut self, tool_name: &str) {
        self.argument_insensitive_tools.remove(tool_name);
    }

    /// Informa se uma tool foi marcada como remembered.
    pub fn is_remembered(&self, tool_name: &str) -> bool {
        self.argument_insensitive_tools.contains(tool_name)
    }

    /// Contagem da cadeia atual (zero quando não há cadeia).
    pub fn current_count(&self) -> u32 {
        self.chain.as_ref().map_or(0, |chain| chain.count)
    }

    /// Identidade da cadeia: tools remembered ignoram os argumentos.
    fn chain_key(&self, tool_name: &str, canonical: &str) -> String {
        if self.argument_insensitive_tools.contains(tool_name) {
            format!("tool\u{0}{tool_name}")
        } else {
            format!("tool\u{0}{tool_name}\u{0}{canonical}")
        }
    }

    /// Se a tool participates da cadeia; tools ignoradas são transparentes.
    fn is_tracked(&self, tool_name: &str) -> bool {
        if !self.config.include.is_empty() && !self.matches_any(&self.config.include, tool_name) {
            return false;
        }
        !self.matches_any(&self.config.exclude, tool_name)
    }

    /// Casa o nome da tool com uma lista de padrões globais.
    fn matches_any(&self, patterns: &[String], tool_name: &str) -> bool {
        patterns
            .iter()
            .any(|pattern| glob_match(pattern, tool_name))
    }
}

/// Forma canônica dos argumentos: ordenação profunda das chaves e stringify.
///
/// Duas chamadas com os mesmos argumentos em ordens diferentes de chaves
/// produzem a mesma forma canônica.
pub fn canonicalize(value: &Value) -> String {
    let sorted = sort_value(value);
    serde_json::to_string(&sorted).unwrap_or_default()
}

/// Ordena as chaves de todos os objetos, recursivamente.
fn sort_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut sorted = Map::new();
            for key in keys {
                if let Some(child) = map.get(key) {
                    sorted.insert(key.clone(), sort_value(child));
                }
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(sort_value).collect()),
        other => other.clone(),
    }
}

/// Trunca a forma canônica para a prévia, marcando o que foi omitido.
fn preview_arguments(canonical: &str, cap: usize) -> String {
    let chars: Vec<char> = canonical.chars().collect();
    if chars.len() <= cap {
        return canonical.to_owned();
    }
    let head: String = chars[..cap].iter().collect();
    format!("{head}… (+{} more chars)", chars.len() - cap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn guard(config: Config) -> RepeatToolReminder {
        RepeatToolReminder::new(config).expect("configuração válida")
    }

    #[test]
    fn nao_avisa_abaixo_do_limiar() {
        let mut guard = guard(Config::default());
        assert!(guard.observe("probe", &json!({"q": 1})).is_none());
        assert!(guard.observe("probe", &json!({"q": 1})).is_none());
        assert_eq!(guard.current_count(), 2);
    }

    #[test]
    fn avisa_no_limiar_com_lembrete_gentil() {
        let mut guard = guard(Config::default());
        assert!(guard.observe("probe", &json!({"q": 1})).is_none());
        assert!(guard.observe("probe", &json!({"q": 1})).is_none());
        let reminder = guard
            .observe("probe", &json!({"q": 1}))
            .expect("lembrete no limiar");
        assert_eq!(reminder.kind, ReminderKind::Gentle);
        assert_eq!(reminder.count, 3);
        assert_eq!(reminder.summary, "probe × 3");
        assert!(
            reminder
                .text
                .contains("repetindo exatamente a mesma chamada")
        );
    }

    #[test]
    fn tool_diferente_reinicia_a_cadeia() {
        let mut guard = guard(Config::default());
        assert!(guard.observe("probe", &json!({"q": 1})).is_none());
        assert!(guard.observe("probe", &json!({"q": 1})).is_none());
        assert!(guard.observe("other", &json!({})).is_none());
        assert_eq!(guard.current_count(), 1);
        assert!(guard.observe("probe", &json!({"q": 1})).is_none());
    }

    #[test]
    fn argumentos_diferentes_reiniciam_a_cadeia() {
        let mut guard = guard(Config::default());
        assert!(guard.observe("probe", &json!({"q": 1})).is_none());
        assert!(guard.observe("probe", &json!({"q": 2})).is_none());
        assert_eq!(guard.current_count(), 1);
    }

    #[test]
    fn ordem_das_chaves_nao_altera_a_cadeia() {
        let mut guard = guard(Config::default());
        let first = json!({"a": 1, "nested": {"x": [1, 2], "y": null}});
        let second = json!({"nested": {"y": null, "x": [1, 2]}, "a": 1});
        assert!(guard.observe("probe", &first).is_none());
        assert!(guard.observe("probe", &second).is_none());
        assert!(guard.observe("probe", &first).is_some());
    }

    #[test]
    fn tool_lembrada_conta_even_com_argumentos_diferentes() {
        let mut guard = guard(Config::default());
        guard.remember("write");
        assert!(guard.is_remembered("write"));
        assert!(guard.observe("write", &json!({"body": "a"})).is_none());
        assert!(guard.observe("write", &json!({"body": "b"})).is_none());
        let reminder = guard
            .observe("write", &json!({"body": "c"}))
            .expect("tool remembered conta apesar dos argumentos");
        assert_eq!(reminder.count, 3);
        assert_eq!(reminder.tool_name, "write");
    }

    #[test]
    fn reset_encerra_a_cadeia() {
        let mut guard = guard(Config::default());
        assert!(guard.observe("probe", &json!({"q": 1})).is_none());
        assert!(guard.observe("probe", &json!({"q": 1})).is_none());
        guard.reset();
        assert_eq!(guard.current_count(), 0);
        assert!(guard.observe("probe", &json!({"q": 1})).is_none());
    }

    #[test]
    fn tool_excluida_e_transparente_para_a_cadeia() {
        let mut guard = guard(Config::default().with_exclude(["other"]));
        assert!(guard.observe("probe", &json!({"q": 1})).is_none());
        assert!(guard.observe("other", &json!({})).is_none());
        assert_eq!(guard.current_count(), 1);
        assert!(guard.observe("probe", &json!({"q": 1})).is_none());
        assert!(guard.observe("probe", &json!({"q": 1})).is_some());
    }

    #[test]
    fn apenas_tools_incluidas_sao_acompanhadas() {
        let mut guard = guard(Config::default().with_include(["pro*"]));
        assert!(guard.observe("other", &json!({})).is_none());
        assert_eq!(guard.current_count(), 0);
        assert!(guard.observe("probe", &json!({})).is_none());
        assert!(guard.observe("probe", &json!({})).is_none());
        assert!(guard.observe("probe", &json!({})).is_some());
    }

    #[test]
    fn restart_count_after_encerra_a_cadeia_sem_contar() {
        let mut guard = guard(Config::default().with_restart_count_after(["wait*"]));
        assert!(guard.observe("probe", &json!({})).is_none());
        assert!(guard.observe("probe", &json!({})).is_none());
        assert!(guard.observe("wait_agent", &json!({})).is_none());
        assert_eq!(guard.current_count(), 0);
        assert!(guard.observe("probe", &json!({})).is_none());
    }

    #[test]
    fn restart_count_after_com_falha_conta_como_chamada_comum() {
        let mut guard = guard(Config::default().with_restart_count_after(["wait*"]));
        assert!(
            guard
                .observe_with_result("wait_agent", &json!({}), false)
                .is_none()
        );
        assert!(
            guard
                .observe_with_result("wait_agent", &json!({}), false)
                .is_none()
        );
        let reminder = guard
            .observe_with_result("wait_agent", &json!({}), false)
            .expect("falha conta");
        assert_eq!(reminder.count, 3);
    }

    #[test]
    fn limiares_posteriores_emitem_lembrete_detalhado() {
        let mut guard = guard(Config::default());
        let mut reminders = Vec::new();
        for _ in 0..5 {
            if let Some(reminder) = guard.observe("probe", &json!({"q": "same"})) {
                reminders.push(reminder);
            }
        }
        assert_eq!(reminders.len(), 2);
        assert_eq!(reminders[0].kind, ReminderKind::Gentle);
        assert_eq!(reminders[0].count, 3);
        let detailed = &reminders[1];
        assert_eq!(detailed.kind, ReminderKind::Detailed);
        assert!(detailed.text.contains("- ferramenta: probe"));
        assert!(detailed.text.contains("- chamadas_consecutivas: 5"));
        assert!(detailed.text.contains(r#"{"q":"same"}"#));
    }

    #[test]
    fn previa_de_argumentos_e_limitada_mas_a_deteccao_usa_a_forma_completa() {
        let mut guard = guard(Config::default().with_arguments_preview_chars(24));
        let big = "x".repeat(400);
        let args = json!({"body": big});
        assert!(guard.observe("probe", &args).is_none());
        assert!(guard.observe("probe", &args).is_none());
        let reminder = guard.observe("probe", &args).expect("lembrete no limiar");
        assert!(
            reminder
                .arguments_preview
                .starts_with(r#"{"body":"xxxxxxxxxxxxxx"#)
        );
        assert!(reminder.arguments_preview.contains("(+387 more chars)"));
    }

    #[test]
    fn configuracao_invalida_falha_alto() {
        assert_eq!(
            RepeatToolReminder::new(Config::default().with_threshold(1)).err(),
            Some(GuardToolsError::InvalidThreshold(1))
        );
        assert_eq!(
            RepeatToolReminder::new(
                Config::default()
                    .with_threshold(3)
                    .with_detailed_thresholds([3])
            )
            .err(),
            Some(GuardToolsError::DuplicateThreshold(3))
        );
        assert_eq!(
            RepeatToolReminder::new(Config::default().with_arguments_preview_chars(0)).err(),
            Some(GuardToolsError::InvalidPreviewChars(0))
        );
    }
}

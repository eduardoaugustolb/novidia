//! Modelo do evento de telemetria.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::TelemetryError;
use crate::sanitize::{sanitize_field, sanitize_text};

/// Versão atual do esquema do evento gravado em disco.
pub const TELEMETRY_EVENT_SCHEMA_VERSION: u32 = 1;

/// Resultado de uma chamada registrada.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventStatus {
    /// A chamada terminou com sucesso.
    Success,
    /// A chamada terminou com erro.
    Error,
}

/// Detalhes de erro de um evento (sempre sanitizados antes de persistir).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TelemetryErrorInfo {
    /// Código estável do erro, quando conhecido.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Mensagem legível, sanitizada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Um evento de uso do harness.
///
/// A estrutura é serializada em JSONL. O campo `version` identifica a versão
/// do esquema para que leitores antigos possam ignorar registros novos.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TelemetryEvent {
    /// Versão do esquema do evento.
    pub version: u32,
    /// Identificador único do evento.
    pub event_id: Uuid,
    /// Sessão a que o evento pertence.
    pub session_id: String,
    /// Modelo usado na chamada.
    pub model: String,
    /// Provedor do modelo.
    pub provider: String,
    /// Tokens de entrada consumidos.
    pub input_tokens: u64,
    /// Tokens de saída gerados.
    pub output_tokens: u64,
    /// Latência observada da chamada, em milissegundos.
    pub latency_ms: u64,
    /// Custo estimado em dólares, quando conhecido.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_cost_usd: Option<f64>,
    /// Ferramentas usadas na chamada.
    #[serde(default)]
    pub tools: Vec<String>,
    /// Situação da chamada.
    pub status: EventStatus,
    /// Detalhes do erro, quando `status` é `Error`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<TelemetryErrorInfo>,
    /// Momento de ocorrência do evento (UTC).
    pub timestamp: DateTime<Utc>,
}

impl TelemetryEvent {
    /// Cria um evento de sucesso com os campos obrigatórios.
    pub fn new(
        session_id: impl Into<String>,
        model: impl Into<String>,
        provider: impl Into<String>,
    ) -> Self {
        Self {
            version: TELEMETRY_EVENT_SCHEMA_VERSION,
            event_id: Uuid::new_v4(),
            session_id: session_id.into(),
            model: model.into(),
            provider: provider.into(),
            input_tokens: 0,
            output_tokens: 0,
            latency_ms: 0,
            estimated_cost_usd: None,
            tools: Vec::new(),
            status: EventStatus::Success,
            error: None,
            timestamp: Utc::now(),
        }
    }

    /// Define os tokens consumidos e gerados.
    #[must_use]
    pub fn with_tokens(mut self, input: u64, output: u64) -> Self {
        self.input_tokens = input;
        self.output_tokens = output;
        self
    }

    /// Define a latência observada.
    #[must_use]
    pub fn with_latency_ms(mut self, latency_ms: u64) -> Self {
        self.latency_ms = latency_ms;
        self
    }

    /// Define o custo estimado.
    #[must_use]
    pub fn with_cost(mut self, cost_usd: f64) -> Self {
        self.estimated_cost_usd = Some(cost_usd);
        self
    }

    /// Define as ferramentas usadas.
    #[must_use]
    pub fn with_tools<I, S>(mut self, tools: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.tools = tools.into_iter().map(Into::into).collect();
        self
    }

    /// Marca o evento como falho, com código e mensagem sanitizados.
    #[must_use]
    pub fn with_error(mut self, code: Option<&str>, message: Option<&str>) -> Self {
        self.status = EventStatus::Error;
        self.error = Some(TelemetryErrorInfo {
            code: code.map(sanitize_field),
            message: message.map(sanitize_field),
        });
        self
    }

    /// Define o instante de ocorrência.
    #[must_use]
    pub fn with_timestamp(mut self, timestamp: DateTime<Utc>) -> Self {
        self.timestamp = timestamp;
        self
    }

    /// Soma de tokens de entrada e saída.
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }

    /// Verifica a versão do esquema e os campos obrigatórios.
    pub fn validate(&self) -> Result<(), TelemetryError> {
        if self.version > TELEMETRY_EVENT_SCHEMA_VERSION {
            return Err(TelemetryError::UnsupportedVersion(
                self.version,
                TELEMETRY_EVENT_SCHEMA_VERSION,
            ));
        }
        if self.model.trim().is_empty() {
            return Err(TelemetryError::InvalidEvent("modelo vazio".to_owned()));
        }
        if self.provider.trim().is_empty() {
            return Err(TelemetryError::InvalidEvent("provider vazio".to_owned()));
        }
        Ok(())
    }

    /// Devolve uma cópia com todos os campos textuais sanitizados.
    #[must_use]
    pub fn sanitized(&self) -> Self {
        let mut copy = self.clone();
        copy.session_id = sanitize_field(&copy.session_id);
        copy.model = sanitize_field(&copy.model);
        copy.provider = sanitize_field(&copy.provider);
        copy.tools = copy
            .tools
            .iter()
            .map(|tool| sanitize_field(tool))
            .filter(|tool| !tool.is_empty())
            .collect();
        if let Some(error) = copy.error.as_mut() {
            error.code = error.code.as_deref().map(sanitize_field);
            error.message = error.message.as_deref().map(sanitize_field);
        }
        copy
    }
}

/// Sanitiza um texto solto, reexportado por conveniência.
pub fn sanitize_message(message: &str) -> String {
    sanitize_text(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_and_sanitizes() {
        let event = TelemetryEvent::new("s1", "kimi", "nvidia")
            .with_tokens(10, 5)
            .with_latency_ms(120)
            .with_tools(["Read"])
            .with_error(Some("401"), Some("token sk-abcdef123456"));
        assert_eq!(event.total_tokens(), 15);
        let sanitized = event.sanitized();
        let error = sanitized.error.expect("erro presente");
        let message = error.message.unwrap_or_default();
        assert!(!message.contains("sk-abcdef123456"));
    }

    #[test]
    fn rejects_future_schema_version() {
        let mut event = TelemetryEvent::new("s1", "kimi", "nvidia");
        event.version = TELEMETRY_EVENT_SCHEMA_VERSION + 1;
        assert!(matches!(
            event.validate(),
            Err(TelemetryError::UnsupportedVersion(_, _))
        ));
    }
}

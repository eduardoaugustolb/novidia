//! Cliente da telemetria do proxy NVIDIA local.
//!
//! O proxy expõe `GET /dashboard/telemetry` com o contrato consumido pelo
//! dashboard web: `{ totals, models, daily, items, runs, events }`. Este
//! cliente lê esse contrato e deriva métricas por modelo (tokens de entrada e
//! saída) e eventos de telemetria equivalentes aos eventos gravados
//! localmente.

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::TelemetryError;
use crate::event::{EventStatus, TelemetryEvent};

/// Caminho do endpoint de telemetria do proxy.
pub const TELEMETRY_PATH: &str = "/dashboard/telemetry";

/// Totais agregados pelo proxy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyTelemetryTotals {
    /// Total de eventos.
    #[serde(default)]
    pub events: u64,
    /// Tokens de entrada.
    #[serde(default)]
    pub input_tokens: u64,
    /// Tokens de saída.
    #[serde(default)]
    pub output_tokens: u64,
    /// Tokens totais.
    #[serde(default)]
    pub total_tokens: u64,
    /// Tokens de prompt estimados.
    #[serde(default)]
    pub prompt_tokens: u64,
    /// Tokens de ferramentas.
    #[serde(default)]
    pub tool_tokens: u64,
    /// Tokens de skills.
    #[serde(default)]
    pub skill_tokens: u64,
    /// Tokens de MCP.
    #[serde(default)]
    pub mcp_tokens: u64,
    /// Chamadas de ferramentas.
    #[serde(default)]
    pub tool_calls: u64,
    /// Chamadas de MCP.
    #[serde(default)]
    pub mcp_calls: u64,
    /// Chamadas de skills.
    #[serde(default)]
    pub skill_calls: u64,
    /// Duração somada, em milissegundos.
    #[serde(default)]
    pub duration_ms: u64,
    /// Eventos com medição confiável do provedor.
    #[serde(default)]
    pub measured_events: u64,
}

/// Agregação por modelo devolvida pelo proxy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyModelTelemetry {
    /// Nome do modelo.
    #[serde(default)]
    pub model: String,
    /// Eventos do modelo.
    #[serde(default)]
    pub events: u64,
    /// Tokens de entrada.
    #[serde(default)]
    pub input_tokens: u64,
    /// Tokens de saída.
    #[serde(default)]
    pub output_tokens: u64,
    /// Tokens totais.
    #[serde(default)]
    pub total_tokens: u64,
    /// Duração somada, em milissegundos.
    #[serde(default)]
    pub duration_ms: u64,
}

/// Agregação por dia e modelo devolvida pelo proxy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyDailyTelemetry {
    /// Dia no formato `YYYY-MM-DD`.
    #[serde(default)]
    pub day: String,
    /// Modelo.
    #[serde(default)]
    pub model: String,
    /// Eventos do dia.
    #[serde(default)]
    pub events: u64,
    /// Tokens de entrada.
    #[serde(default)]
    pub input_tokens: u64,
    /// Tokens de saída.
    #[serde(default)]
    pub output_tokens: u64,
    /// Tokens totais.
    #[serde(default)]
    pub total_tokens: u64,
}

/// Uso agregado de uma ferramenta, MCP ou skill.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyItemTelemetry {
    /// Tipo do item (`tool`, `mcp`, `skill`).
    #[serde(default)]
    pub kind: String,
    /// Nome do item.
    #[serde(default)]
    pub name: String,
    /// Modelo associado.
    #[serde(default)]
    pub model: String,
    /// Chamadas.
    #[serde(default)]
    pub calls: u64,
    /// Tokens associados.
    #[serde(default)]
    pub tokens: u64,
    /// Duração somada, em milissegundos.
    #[serde(default)]
    pub duration_ms: u64,
    /// Dias de uso.
    #[serde(default)]
    pub days: u64,
    /// Último dia de uso.
    #[serde(default)]
    pub last_day: Option<String>,
    /// Se a medição é confiável.
    #[serde(default)]
    pub measured: bool,
}

/// Execução individual registrada pelo proxy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyRunTelemetry {
    /// Identificador da execução.
    #[serde(default)]
    pub id: u64,
    /// Momento da execução.
    #[serde(default)]
    pub at: Option<String>,
    /// Modelo.
    #[serde(default)]
    pub model: String,
    /// Conta usada.
    #[serde(default)]
    pub account: Option<String>,
    /// Tipo do item.
    #[serde(default)]
    pub kind: String,
    /// Nome do item.
    #[serde(default)]
    pub name: String,
    /// Duração em milissegundos.
    #[serde(default)]
    pub duration_ms: u64,
    /// Tokens associados.
    #[serde(default)]
    pub tokens: u64,
    /// Origem da medição (`observado` ou `cliente`).
    #[serde(default)]
    pub source: String,
}

/// Evento bruto de telemetria do proxy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyTelemetryEvent {
    /// Identificador do evento.
    #[serde(default)]
    pub id: u64,
    /// Momento do evento (ISO 8601).
    #[serde(default)]
    pub at: Option<String>,
    /// Modelo.
    #[serde(default)]
    pub model: String,
    /// Conta usada.
    #[serde(default)]
    pub account: Option<String>,
    /// Transporte utilizado.
    #[serde(default)]
    pub transport: Option<String>,
    /// Duração em milissegundos.
    #[serde(default)]
    pub duration_ms: u64,
    /// Se os tokens vieram do provedor.
    #[serde(default)]
    pub measured: bool,
    /// Tokens de entrada.
    #[serde(default)]
    pub input_tokens: u64,
    /// Tokens de saída.
    #[serde(default)]
    pub output_tokens: u64,
    /// Tokens totais.
    #[serde(default)]
    pub total_tokens: u64,
    /// Tokens de prompt.
    #[serde(default)]
    pub prompt_tokens: u64,
    /// Tokens de ferramentas.
    #[serde(default)]
    pub tool_tokens: u64,
    /// Tokens de skills.
    #[serde(default)]
    pub skill_tokens: u64,
    /// Tokens de MCP.
    #[serde(default)]
    pub mcp_tokens: u64,
    /// Ferramentas declaradas na requisição.
    #[serde(default)]
    pub declared_tools: u64,
    /// MCPs declarados na requisição.
    #[serde(default)]
    pub declared_mcps: u64,
    /// Skills declaradas na requisição.
    #[serde(default)]
    pub declared_skills: u64,
    /// Chamadas de ferramentas.
    #[serde(default)]
    pub tool_calls: u64,
    /// Chamadas de MCP.
    #[serde(default)]
    pub mcp_calls: u64,
    /// Chamadas de skills.
    #[serde(default)]
    pub skill_calls: u64,
}

/// Instantâneo da telemetria do proxy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyTelemetrySnapshot {
    /// Totais gerais.
    #[serde(default)]
    pub totals: ProxyTelemetryTotals,
    /// Agregações por modelo.
    #[serde(default)]
    pub models: Vec<ProxyModelTelemetry>,
    /// Agregações por dia.
    #[serde(default)]
    pub daily: Vec<ProxyDailyTelemetry>,
    /// Uso de ferramentas, MCPs e skills.
    #[serde(default)]
    pub items: Vec<ProxyItemTelemetry>,
    /// Execuções individuais.
    #[serde(default)]
    pub runs: Vec<ProxyRunTelemetry>,
    /// Eventos brutos (últimos 500 no proxy).
    #[serde(default)]
    pub events: Vec<ProxyTelemetryEvent>,
}

/// Tokens consumidos por modelo, derivado da telemetria do proxy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelTokenUsage {
    /// Nome do modelo.
    pub model: String,
    /// Eventos do modelo.
    pub events: u64,
    /// Tokens de entrada.
    pub input_tokens: u64,
    /// Tokens de saída.
    pub output_tokens: u64,
    /// Tokens totais.
    pub total_tokens: u64,
    /// Duração somada, em milissegundos.
    pub duration_ms: u64,
}

impl ProxyTelemetrySnapshot {
    /// Tokens por modelo, ordenados por total decrescente.
    pub fn model_token_usage(&self) -> Vec<ModelTokenUsage> {
        let mut usage: Vec<ModelTokenUsage> = self
            .models
            .iter()
            .map(|model| ModelTokenUsage {
                model: model.model.clone(),
                events: model.events,
                input_tokens: model.input_tokens,
                output_tokens: model.output_tokens,
                total_tokens: model.total_tokens,
                duration_ms: model.duration_ms,
            })
            .collect();
        usage.sort_by_key(|entry| std::cmp::Reverse(entry.total_tokens));
        usage
    }

    /// Converte os eventos brutos do proxy em eventos de telemetria locais.
    ///
    /// O proxy não conhece o id da sessão do harness; por isso a sessão é
    /// identificada como `proxy`.
    pub fn to_telemetry_events(&self) -> Vec<TelemetryEvent> {
        self.events
            .iter()
            .map(|event| {
                let timestamp = event
                    .at
                    .as_deref()
                    .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
                    .map_or_else(Utc::now, |value| value.with_timezone(&Utc));
                let mut telemetry = TelemetryEvent::new("proxy", &event.model, "nvidia")
                    .with_tokens(event.input_tokens, event.output_tokens)
                    .with_latency_ms(event.duration_ms)
                    .with_timestamp(timestamp);
                telemetry.status = EventStatus::Success;
                telemetry
            })
            .collect()
    }
}

/// Cliente HTTP simples do endpoint de telemetria do proxy.
#[derive(Debug, Clone)]
pub struct ProxyTelemetryClient {
    base_url: String,
    client: reqwest::Client,
}

impl ProxyTelemetryClient {
    /// Cria o cliente apontando para a base do proxy (ex.: `http://127.0.0.1:8788`).
    pub fn new(base_url: impl Into<String>) -> Result<Self, TelemetryError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent("novidia-telemetry/0.1")
            .build()?;
        Ok(Self {
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            client,
        })
    }

    /// Base URL configurada.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// URL completa do endpoint de telemetria.
    pub fn endpoint(&self) -> String {
        format!("{}{TELEMETRY_PATH}", self.base_url)
    }

    /// Lê o instantâneo de telemetria do proxy.
    pub async fn fetch(&self) -> Result<ProxyTelemetrySnapshot, TelemetryError> {
        let response = self.client.get(self.endpoint()).send().await?;
        if !response.status().is_success() {
            return Err(TelemetryError::Config(format!(
                "proxy respondeu HTTP {} em {}",
                response.status().as_u16(),
                self.endpoint()
            )));
        }
        let snapshot: ProxyTelemetrySnapshot = response.json().await?;
        Ok(snapshot)
    }

    /// Tokens por modelo derivados do proxy.
    pub async fn model_token_usage(&self) -> Result<Vec<ModelTokenUsage>, TelemetryError> {
        Ok(self.fetch().await?.model_token_usage())
    }

    /// Eventos de telemetria derivados do proxy.
    pub async fn telemetry_events(&self) -> Result<Vec<TelemetryEvent>, TelemetryError> {
        Ok(self.fetch().await?.to_telemetry_events())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proxy_contract() {
        let payload = r#"{
            "totals": { "events": 2, "input_tokens": 30, "output_tokens": 5, "total_tokens": 35 },
            "models": [{ "model": "kimi", "events": 2, "input_tokens": 30, "output_tokens": 5, "total_tokens": 35 }],
            "daily": [], "items": [], "runs": [],
            "events": [{ "id": 1, "at": "2026-01-02T03:04:05.000Z", "model": "kimi", "duration_ms": 120, "input_tokens": 30, "output_tokens": 5 }]
        }"#;
        let snapshot: ProxyTelemetrySnapshot = serde_json::from_str(payload).expect("json válido");
        assert_eq!(snapshot.totals.events, 2);
        let usage = snapshot.model_token_usage();
        assert_eq!(usage.len(), 1);
        assert_eq!(usage[0].total_tokens, 35);
        let events = snapshot.to_telemetry_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].total_tokens(), 35);
        assert_eq!(events[0].latency_ms, 120);
    }

    #[test]
    fn tolerates_missing_sections() {
        let snapshot: ProxyTelemetrySnapshot = serde_json::from_str("{}").expect("json válido");
        assert!(snapshot.models.is_empty());
        assert_eq!(snapshot.totals.events, 0);
    }
}

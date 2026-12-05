//! Exportação de relatórios de telemetria (JSON/CSV) e envio remoto
//! opcional, sempre sujeito a consentimento e opt-out.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::aggregate::{AggregateReport, GroupMetrics};
use crate::error::TelemetryError;
use crate::event::TelemetryEvent;
use crate::sanitize::pseudonymize;

/// Formatos suportados na exportação.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    /// JSON (pretty-printed).
    Json,
    /// CSV (uma linha por grupo).
    Csv,
}

/// Nível de privacidade aplicado antes de exportar ou enviar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyMode {
    /// Mantém os identificadores originais.
    Full,
    /// Substitui identificadores de sessão por pseudônimos estáveis.
    #[default]
    Anonymized,
}

/// Motivo pelo qual um envio foi dispensado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// O opt-out global está ligado.
    OptOut,
    /// Não há consentimento explícito do usuário.
    NoConsent,
    /// Nenhum endpoint configurado.
    NoEndpoint,
    /// A privacidade está desligada e o conteúdo exige identificadores.
    PrivacyDisabled,
}

/// Status de uma tentativa de envio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "status", content = "detail")]
pub enum DeliveryStatus {
    /// O relatório foi entregue.
    Delivered {
        /// Código HTTP da resposta.
        http_status: u16,
    },
    /// Nada foi enviado; o motivo está explícito.
    Skipped {
        /// Motivo da dispensa.
        reason: SkipReason,
    },
    /// O envio falhou após as tentativas disponíveis.
    Failed {
        /// Quantidade de tentativas realizadas.
        attempts: u32,
        /// Descrição da falha.
        reason: String,
    },
}

impl DeliveryStatus {
    /// Indica se o relatório chegou ao destino.
    pub fn is_delivered(&self) -> bool {
        matches!(self, DeliveryStatus::Delivered { .. })
    }
}

/// Configuração do [`Exporter`], serializável em YAML/JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExporterConfig {
    /// Endpoint HTTP que recebe o relatório. `None` desabilita o envio.
    #[serde(default)]
    pub endpoint: Option<String>,
    /// Consentimento explícito do usuário para enviar dados.
    #[serde(default)]
    pub consent: bool,
    /// Opt-out global: mesmo com consentimento, nada é enviado.
    #[serde(default)]
    pub opt_out: bool,
    /// Modo de privacidade aplicado aos eventos exportados.
    #[serde(default)]
    pub privacy: PrivacyMode,
    /// Timeout das requisições, em segundos.
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    /// Quantidade máxima de tentativas por envio.
    #[serde(default = "default_max_retries")]
    pub max_retries: u32,
    /// User-Agent enviado nas requisições.
    #[serde(default = "default_user_agent")]
    pub user_agent: String,
}

fn default_timeout_secs() -> u64 {
    10
}

fn default_max_retries() -> u32 {
    3
}

fn default_user_agent() -> String {
    "novidia-telemetry/0.1".to_owned()
}

impl Default for ExporterConfig {
    fn default() -> Self {
        Self {
            endpoint: None,
            consent: false,
            opt_out: false,
            privacy: PrivacyMode::Anonymized,
            timeout_secs: default_timeout_secs(),
            max_retries: default_max_retries(),
            user_agent: default_user_agent(),
        }
    }
}

impl ExporterConfig {
    /// Lê a configuração de um documento YAML.
    pub fn from_yaml_str(content: &str) -> Result<Self, TelemetryError> {
        let config: Self = serde_yaml::from_str(content)?;
        Ok(config)
    }

    /// Lê a configuração de um documento JSON.
    pub fn from_json_str(content: &str) -> Result<Self, TelemetryError> {
        let config: Self = serde_json::from_str(content)?;
        Ok(config)
    }
}

/// Exportador de relatórios de telemetria.
#[derive(Debug, Clone)]
pub struct Exporter {
    config: ExporterConfig,
    client: reqwest::Client,
}

impl Exporter {
    /// Cria o exportador a partir da configuração.
    pub fn new(config: ExporterConfig) -> Result<Self, TelemetryError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(config.timeout_secs.max(1)))
            .user_agent(config.user_agent.clone())
            .build()?;
        Ok(Self { config, client })
    }

    /// Configuração efetiva.
    pub fn config(&self) -> &ExporterConfig {
        &self.config
    }

    /// Exporta o relatório como JSON.
    pub fn export_json(&self, report: &AggregateReport) -> Result<String, TelemetryError> {
        Ok(serde_json::to_string_pretty(report)?)
    }

    /// Exporta o relatório como CSV.
    pub fn export_csv(&self, report: &AggregateReport) -> Result<String, TelemetryError> {
        Ok(csv_for(report))
    }

    /// Exporta eventos brutos como JSON, aplicando o modo de privacidade.
    pub fn export_events_json(&self, events: &[TelemetryEvent]) -> Result<String, TelemetryError> {
        let events: Vec<TelemetryEvent> = events
            .iter()
            .map(|event| match self.config.privacy {
                PrivacyMode::Full => event.sanitized(),
                PrivacyMode::Anonymized => {
                    let mut copy = event.sanitized();
                    copy.session_id = pseudonymize(&copy.session_id);
                    copy
                }
            })
            .collect();
        Ok(serde_json::to_string_pretty(&events)?)
    }

    /// Exporta eventos brutos como CSV, aplicando o modo de privacidade.
    pub fn export_events_csv(&self, events: &[TelemetryEvent]) -> Result<String, TelemetryError> {
        let mut out = String::from(
            "event_id,session_id,model,provider,input_tokens,output_tokens,latency_ms,status,timestamp\n",
        );
        for event in events {
            let session_id = match self.config.privacy {
                PrivacyMode::Full => event.session_id.clone(),
                PrivacyMode::Anonymized => pseudonymize(&event.session_id),
            };
            let status = match event.status {
                crate::event::EventStatus::Success => "success",
                crate::event::EventStatus::Error => "error",
            };
            let row = [
                event.event_id.to_string(),
                session_id,
                event.model.clone(),
                event.provider.clone(),
                event.input_tokens.to_string(),
                event.output_tokens.to_string(),
                event.latency_ms.to_string(),
                status.to_owned(),
                event.timestamp.to_rfc3339(),
            ];
            out.push_str(&csv_row(&row));
        }
        Ok(out)
    }

    /// Envia o relatório ao endpoint configurado.
    ///
    /// Nada é enviado quando o opt-out está ligado, quando não há consentimento
    /// explícito ou quando não há endpoint configurado.
    pub async fn send(&self, report: &AggregateReport) -> Result<DeliveryStatus, TelemetryError> {
        if let Some(reason) = self.skip_reason() {
            return Ok(DeliveryStatus::Skipped { reason });
        }
        let Some(endpoint) = self.config.endpoint.clone() else {
            return Ok(DeliveryStatus::Skipped {
                reason: SkipReason::NoEndpoint,
            });
        };
        let payload = serde_json::to_string(report)?;
        self.post_json(&endpoint, &payload).await
    }

    /// Envia eventos brutos ao endpoint configurado.
    pub async fn send_events(
        &self,
        events: &[TelemetryEvent],
    ) -> Result<DeliveryStatus, TelemetryError> {
        if let Some(reason) = self.skip_reason() {
            return Ok(DeliveryStatus::Skipped { reason });
        }
        let Some(endpoint) = self.config.endpoint.clone() else {
            return Ok(DeliveryStatus::Skipped {
                reason: SkipReason::NoEndpoint,
            });
        };
        let payload = self.export_events_json(events)?;
        self.post_json(&endpoint, &payload).await
    }

    /// Grava o relatório em disco no formato pedido.
    pub fn write_to_path(
        &self,
        report: &AggregateReport,
        path: &Path,
        format: ExportFormat,
    ) -> anyhow::Result<()> {
        let content = match format {
            ExportFormat::Json => self.export_json(report)?,
            ExportFormat::Csv => self.export_csv(report)?,
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, content)?;
        Ok(())
    }

    fn skip_reason(&self) -> Option<SkipReason> {
        if self.config.opt_out {
            return Some(SkipReason::OptOut);
        }
        if !self.config.consent {
            return Some(SkipReason::NoConsent);
        }
        None
    }

    async fn post_json(
        &self,
        endpoint: &str,
        payload: &str,
    ) -> Result<DeliveryStatus, TelemetryError> {
        let attempts = self.config.max_retries.max(1);
        let mut last_error = String::new();
        for attempt in 1..=attempts {
            let result = self
                .client
                .post(endpoint)
                .header("content-type", "application/json")
                .body(payload.to_owned())
                .send()
                .await;
            match result {
                Ok(response) => {
                    let status = response.status();
                    if status.is_success() {
                        return Ok(DeliveryStatus::Delivered {
                            http_status: status.as_u16(),
                        });
                    }
                    last_error = format!("HTTP {}", status.as_u16());
                    if !status.is_server_error() && status.as_u16() != 429 {
                        return Ok(DeliveryStatus::Failed {
                            attempts: attempt,
                            reason: last_error,
                        });
                    }
                }
                Err(error) => {
                    last_error = error.to_string();
                }
            }
            if attempt < attempts {
                tokio::time::sleep(Duration::from_millis(100 * u64::from(attempt))).await;
            }
        }
        Ok(DeliveryStatus::Failed {
            attempts,
            reason: last_error,
        })
    }
}

fn csv_for(report: &AggregateReport) -> String {
    let mut out = String::from(
        "dimension,key,events,sessions,input_tokens,output_tokens,total_tokens,latency_p50_ms,latency_p95_ms,errors,error_rate,estimated_cost_usd,tool_calls\n",
    );
    let rows: [(&str, &[GroupMetrics]); 4] = [
        ("model", &report.by_model),
        ("provider", &report.by_provider),
        ("day", &report.by_day),
        ("tool", &report.by_tool),
    ];
    for (dimension, groups) in rows {
        for group in groups {
            let row = [
                dimension.to_owned(),
                group.key.clone(),
                group.events.to_string(),
                group.sessions.to_string(),
                group.input_tokens.to_string(),
                group.output_tokens.to_string(),
                group.total_tokens.to_string(),
                group.latency_p50_ms.to_string(),
                group.latency_p95_ms.to_string(),
                group.errors.to_string(),
                group.error_rate.to_string(),
                group.estimated_cost_usd.to_string(),
                group.tool_calls.to_string(),
            ];
            out.push_str(&csv_row(&row));
        }
    }
    out
}

fn csv_row(values: &[String]) -> String {
    let mut row = String::new();
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            row.push(',');
        }
        if value.contains(',') || value.contains('"') || value.contains('\n') {
            row.push('"');
            row.push_str(&value.replace('"', "\"\""));
            row.push('"');
        } else {
            row.push_str(value);
        }
    }
    row.push('\n');
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aggregate::Aggregator;

    #[test]
    fn csv_has_header_and_rows() {
        let event = TelemetryEvent::new("s1", "kimi", "nvidia").with_tokens(3, 4);
        let report = Aggregator::aggregate(&[event]);
        let csv = csv_for(&report);
        assert!(csv.starts_with("dimension,key,events"));
        assert!(csv.contains("model,kimi"));
    }

    #[test]
    fn yaml_config_roundtrip() {
        let config = ExporterConfig::from_yaml_str("endpoint: http://localhost/x\nconsent: true\n")
            .expect("yaml válido");
        assert!(config.consent);
        assert_eq!(config.endpoint.as_deref(), Some("http://localhost/x"));
    }
}

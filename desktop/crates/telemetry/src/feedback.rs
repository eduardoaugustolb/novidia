//! Coleta e envio de feedback do usuário.
//!
//! O feedback é uma mensagem livre, opcionalmente categorizada, com contexto e
//! anexos. Como no harness original, o registro de um feedback é o que autoriza
//! o seu envio: sem consentimento explícito (e sem opt-out global), nada sai
//! da máquina.

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::TelemetryError;
use crate::sanitize::{pseudonymize, sanitize_field, truncate_chars};

/// Tamanho máximo (em bytes UTF-8) da mensagem de feedback.
pub const MAX_MESSAGE_BYTES: usize = 8 * 1024;

/// Tamanho máximo (em bytes) de cada anexo.
pub const MAX_ATTACHMENT_BYTES: usize = 1024 * 1024;

/// Taxonomia fixa de categorias de feedback (mesma do harness original).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FeedbackCategory {
    /// Resultado da tarefa.
    TaskResult,
    /// Seguimento de instruções.
    InstructionFollowing,
    /// Interação com o produto.
    ProductInteraction,
    /// Estabilidade do serviço.
    ServiceStability,
    /// Custo de recursos.
    ResourceCost,
    /// Segurança, privacidade e permissões.
    SecurityPrivacyPermission,
    /// Qualquer outra situação.
    Other,
}

impl FeedbackCategory {
    /// Identificador textual estável da categoria.
    pub fn as_str(self) -> &'static str {
        match self {
            FeedbackCategory::TaskResult => "task-result",
            FeedbackCategory::InstructionFollowing => "instruction-following",
            FeedbackCategory::ProductInteraction => "product-interaction",
            FeedbackCategory::ServiceStability => "service-stability",
            FeedbackCategory::ResourceCost => "resource-cost",
            FeedbackCategory::SecurityPrivacyPermission => "security-privacy-permission",
            FeedbackCategory::Other => "other",
        }
    }

    /// Lista de categorias, na ordem canônica.
    pub fn all() -> [FeedbackCategory; 7] {
        [
            FeedbackCategory::TaskResult,
            FeedbackCategory::InstructionFollowing,
            FeedbackCategory::ProductInteraction,
            FeedbackCategory::ServiceStability,
            FeedbackCategory::ResourceCost,
            FeedbackCategory::SecurityPrivacyPermission,
            FeedbackCategory::Other,
        ]
    }
}

/// Avaliação opcional do usuário.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FeedbackRating {
    /// Avaliação positiva.
    Positive,
    /// Avaliação negativa.
    Negative,
}

/// Anexo do feedback (nome, tipo e conteúdo em base64).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedbackAttachment {
    /// Nome sugerido do arquivo.
    pub name: String,
    /// Tipo MIME do conteúdo.
    pub content_type: String,
    /// Conteúdo codificado em base64.
    pub data_base64: String,
}

impl FeedbackAttachment {
    /// Cria um anexo a partir dos bytes brutos.
    pub fn from_bytes(
        name: impl Into<String>,
        content_type: impl Into<String>,
        bytes: &[u8],
    ) -> Result<Self, TelemetryError> {
        if bytes.len() > MAX_ATTACHMENT_BYTES {
            return Err(TelemetryError::InvalidFeedback(format!(
                "anexo excede {MAX_ATTACHMENT_BYTES} bytes"
            )));
        }
        Ok(Self {
            name: sanitize_field(&name.into()),
            content_type: sanitize_field(&content_type.into()),
            data_base64: base64_encode(bytes),
        })
    }

    /// Decodifica o conteúdo do anexo.
    pub fn decode(&self) -> Result<Vec<u8>, TelemetryError> {
        base64_decode(&self.data_base64)
            .ok_or_else(|| TelemetryError::InvalidFeedback("anexo não é base64 válido".to_owned()))
    }
}

/// Feedback do usuário sobre uma sessão ou uma mensagem.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Feedback {
    /// Identificador único do feedback.
    pub id: Uuid,
    /// Sessão relacionada, quando conhecida.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Mensagem do usuário (obrigatória).
    pub message: String,
    /// Categoria escolhida.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<FeedbackCategory>,
    /// Avaliação opcional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<FeedbackRating>,
    /// Contexto opcional (modelo, trecho de log, etc.).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// Anexos opcionais.
    #[serde(default)]
    pub attachments: Vec<FeedbackAttachment>,
    /// Momento de criação.
    pub created_at: DateTime<Utc>,
}

impl Feedback {
    /// Cria um feedback com a mensagem informada.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            session_id: None,
            message: message.into(),
            category: None,
            rating: None,
            context: None,
            attachments: Vec::new(),
            created_at: Utc::now(),
        }
    }

    /// Define a sessão relacionada.
    #[must_use]
    pub fn with_session(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    /// Define a categoria.
    #[must_use]
    pub fn with_category(mut self, category: FeedbackCategory) -> Self {
        self.category = Some(category);
        self
    }

    /// Define a avaliação.
    #[must_use]
    pub fn with_rating(mut self, rating: FeedbackRating) -> Self {
        self.rating = Some(rating);
        self
    }

    /// Define o contexto.
    #[must_use]
    pub fn with_context(mut self, context: impl Into<String>) -> Self {
        self.context = Some(context.into());
        self
    }

    /// Acrescenta um anexo.
    pub fn with_attachment(
        mut self,
        attachment: FeedbackAttachment,
    ) -> Result<Self, TelemetryError> {
        if self.attachments.len() >= 8 {
            return Err(TelemetryError::InvalidFeedback(
                "no máximo 8 anexos por feedback".to_owned(),
            ));
        }
        self.attachments.push(attachment);
        Ok(self)
    }

    /// Valida tamanho e conteúdo obrigatório.
    pub fn validate(&self) -> Result<(), TelemetryError> {
        if self.message.trim().is_empty() {
            return Err(TelemetryError::InvalidFeedback(
                "mensagem de feedback vazia".to_owned(),
            ));
        }
        if self.message.len() > MAX_MESSAGE_BYTES {
            return Err(TelemetryError::InvalidFeedback(format!(
                "mensagem excede {MAX_MESSAGE_BYTES} bytes"
            )));
        }
        Ok(())
    }

    /// Devolve uma cópia sanitizada, com a sessão pseudonimizada.
    #[must_use]
    pub fn sanitized(&self) -> Self {
        let mut copy = self.clone();
        copy.message = truncate_chars(&sanitize_field(&copy.message), MAX_MESSAGE_BYTES);
        copy.context = copy
            .context
            .as_deref()
            .map(|value| truncate_chars(&sanitize_field(value), MAX_MESSAGE_BYTES));
        copy.session_id = copy.session_id.as_deref().map(pseudonymize);
        copy
    }
}

/// Motivo pelo qual o envio de feedback foi dispensado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackSkipReason {
    /// O opt-out global está ligado.
    OptOut,
    /// Não há consentimento explícito do usuário.
    NoConsent,
    /// Nenhum endpoint configurado.
    NoEndpoint,
}

/// Status do envio de um feedback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "status", content = "detail")]
pub enum FeedbackDeliveryStatus {
    /// O feedback foi entregue.
    Delivered {
        /// Código HTTP da resposta.
        http_status: u16,
        /// Identificador do feedback enviado.
        feedback_id: Uuid,
    },
    /// Nada foi enviado; o motivo está explícito.
    Skipped {
        /// Motivo da dispensa.
        reason: FeedbackSkipReason,
    },
    /// O envio falhou após as tentativas disponíveis.
    Failed {
        /// Quantidade de tentativas realizadas.
        attempts: u32,
        /// Descrição da falha.
        reason: String,
        /// Identificador do feedback que falhou.
        feedback_id: Uuid,
    },
}

impl FeedbackDeliveryStatus {
    /// Indica se o feedback chegou ao destino.
    pub fn is_delivered(&self) -> bool {
        matches!(self, FeedbackDeliveryStatus::Delivered { .. })
    }
}

/// Configuração do [`FeedbackCollector`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeedbackCollectorConfig {
    /// Endpoint que recebe o feedback. `None` desabilita o envio.
    #[serde(default)]
    pub endpoint: Option<String>,
    /// Consentimento explícito do usuário.
    #[serde(default)]
    pub consent: bool,
    /// Opt-out global.
    #[serde(default)]
    pub opt_out: bool,
    /// Quantidade máxima de tentativas de envio.
    #[serde(default = "default_attempts")]
    pub max_attempts: u32,
    /// Espera base entre tentativas, em milissegundos.
    #[serde(default = "default_backoff_ms")]
    pub backoff_ms: u64,
    /// Timeout das requisições, em segundos.
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
}

fn default_attempts() -> u32 {
    3
}

fn default_backoff_ms() -> u64 {
    500
}

fn default_timeout_secs() -> u64 {
    10
}

impl Default for FeedbackCollectorConfig {
    fn default() -> Self {
        Self {
            endpoint: None,
            consent: false,
            opt_out: false,
            max_attempts: default_attempts(),
            backoff_ms: default_backoff_ms(),
            timeout_secs: default_timeout_secs(),
        }
    }
}

/// Coletor de feedback do usuário.
#[derive(Debug, Clone)]
pub struct FeedbackCollector {
    config: FeedbackCollectorConfig,
    client: reqwest::Client,
}

impl FeedbackCollector {
    /// Cria o coletor a partir da configuração.
    pub fn new(config: FeedbackCollectorConfig) -> Result<Self, TelemetryError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(config.timeout_secs.max(1)))
            .user_agent("novidia-telemetry/0.1")
            .build()?;
        Ok(Self { config, client })
    }

    /// Configuração efetiva.
    pub fn config(&self) -> &FeedbackCollectorConfig {
        &self.config
    }

    /// Envia o feedback informado.
    ///
    /// O feedback é sanitizado e validado antes de qualquer requisição. Sem
    /// consentimento explícito, com opt-out ligado ou sem endpoint, nada é
    /// enviado e o status informa o motivo.
    pub async fn submit(
        &self,
        feedback: Feedback,
    ) -> Result<FeedbackDeliveryStatus, TelemetryError> {
        let feedback = feedback.sanitized();
        feedback.validate()?;
        if self.config.opt_out {
            return Ok(FeedbackDeliveryStatus::Skipped {
                reason: FeedbackSkipReason::OptOut,
            });
        }
        if !self.config.consent {
            return Ok(FeedbackDeliveryStatus::Skipped {
                reason: FeedbackSkipReason::NoConsent,
            });
        }
        let Some(endpoint) = self.config.endpoint.clone() else {
            return Ok(FeedbackDeliveryStatus::Skipped {
                reason: FeedbackSkipReason::NoEndpoint,
            });
        };
        let payload = serde_json::to_string(&feedback)?;
        let attempts = self.config.max_attempts.max(1);
        let mut last_error = String::new();
        for attempt in 1..=attempts {
            let result = self
                .client
                .post(&endpoint)
                .header("content-type", "application/json")
                .body(payload.clone())
                .send()
                .await;
            match result {
                Ok(response) => {
                    let status = response.status();
                    if status.is_success() {
                        return Ok(FeedbackDeliveryStatus::Delivered {
                            http_status: status.as_u16(),
                            feedback_id: feedback.id,
                        });
                    }
                    last_error = format!("HTTP {}", status.as_u16());
                    if !status.is_server_error() && status.as_u16() != 429 {
                        return Ok(FeedbackDeliveryStatus::Failed {
                            attempts: attempt,
                            reason: last_error,
                            feedback_id: feedback.id,
                        });
                    }
                }
                Err(error) => {
                    last_error = error.to_string();
                }
            }
            if attempt < attempts {
                tokio::time::sleep(Duration::from_millis(self.config.backoff_ms)).await;
            }
        }
        Ok(FeedbackDeliveryStatus::Failed {
            attempts,
            reason: last_error,
            feedback_id: feedback.id,
        })
    }
}

const BASE64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Codifica bytes em base64 (padrão, com padding).
pub fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).copied().map_or(0, u32::from);
        let b2 = chunk.get(2).copied().map_or(0, u32::from);
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(BASE64_ALPHABET[((triple >> 18) & 0x3f) as usize] as char);
        out.push(BASE64_ALPHABET[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(BASE64_ALPHABET[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(BASE64_ALPHABET[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Decodifica base64 padrão; devolve `None` quando o conteúdo é inválido.
pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    for character in input.chars() {
        if character == '=' {
            break;
        }
        if character.is_whitespace() {
            continue;
        }
        let value = BASE64_ALPHABET
            .iter()
            .position(|candidate| *candidate as char == character)? as u32;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrip() {
        let data = b"conteudo do anexo";
        let encoded = base64_encode(data);
        assert_eq!(base64_decode(&encoded), Some(data.to_vec()));
    }

    #[test]
    fn rejects_empty_message() {
        let feedback = Feedback::new("   ");
        assert!(feedback.validate().is_err());
    }

    #[test]
    fn sanitizes_session() {
        let feedback = Feedback::new("olá").with_session("sess-1");
        let sanitized = feedback.sanitized();
        assert!(
            sanitized
                .session_id
                .is_some_and(|id| id.starts_with("anon-"))
        );
    }
}

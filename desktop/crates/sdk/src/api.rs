//! Tipos publicos da API do harness local.
//!
//! Os tipos sao deliberadamente tolerantes: campos opcionais aceitam ausencia,
//! listas aceitam `[{...}]` ou `{"items": [...]}`, e ids de evento aceitam
//! numero ou string. Isso permite consumir tanto o host Rust atual quanto
//! variantes pequenas do harness original.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// Estado ciclo de vida de uma sessao.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionState {
    /// Sessao ociosa.
    Idle,
    /// Turno em execucao.
    Running,
    /// Aguardando aprovacao de tool.
    WaitingApproval,
    /// Cancelada pelo usuario ou pelo host.
    Cancelled,
    /// Concluida.
    Completed,
    /// Falhou.
    Failed,
    /// Estado desconhecido, preservado para forward compatibility.
    #[default]
    Unknown,
}

/// Mensagem persistida dentro de uma sessao.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Message {
    /// Identificador da mensagem.
    #[serde(default)]
    pub id: String,
    /// Papel (`user`, `assistant`, `system`, ...).
    #[serde(default)]
    pub role: String,
    /// Texto renderizado da mensagem.
    #[serde(default)]
    pub text: String,
    /// Timestamp RFC 3339.
    #[serde(default)]
    pub created_at: String,
}

/// Aprovacao de tool pendente.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct PermissionRequest {
    /// Identificador da aprovacao pendente.
    #[serde(default)]
    pub id: String,
    /// Sessao dona da aprovacao.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Nome da tool.
    #[serde(default)]
    pub tool: String,
    /// Argumentos da chamada.
    #[serde(default)]
    pub arguments: Value,
    /// Timestamp RFC 3339.
    #[serde(default)]
    pub created_at: String,
}

/// Sessao exposta pelo host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Session {
    /// Identificador da sessao.
    #[serde(default)]
    pub id: String,
    /// Titulo legivel.
    #[serde(default)]
    pub title: String,
    /// Modelo selecionado.
    #[serde(default)]
    pub model: Option<String>,
    /// Diretorio de trabalho.
    #[serde(default)]
    pub workspace: Option<String>,
    /// Estado ciclo de vida.
    #[serde(default)]
    pub state: SessionState,
    /// Timestamp de criacao.
    #[serde(default)]
    pub created_at: String,
    /// Timestamp da ultima atualizacao.
    #[serde(default)]
    pub updated_at: String,
    /// Quantidade de mensagens.
    #[serde(default)]
    pub message_count: usize,
    /// Mensagens, quando o host retorna a projecao completa.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub messages: Option<Vec<Message>>,
    /// Aprovacao pendente, quando existe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_approval: Option<PermissionRequest>,
}

/// Evento de sessao transportado por SSE.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Event {
    /// Cursor monotonico por sessao; usado em `Last-Event-ID`.
    #[serde(default, deserialize_with = "de_event_id")]
    pub id: u64,
    /// Sessao dona do evento.
    #[serde(default)]
    pub session_id: String,
    /// Tipo do evento (`agent.started`, `assistant.delta`, ...).
    #[serde(rename = "type")]
    pub kind: String,
    /// Payload livre do evento.
    #[serde(default)]
    pub data: Value,
    /// Timestamp RFC 3339.
    #[serde(default)]
    pub created_at: String,
}

fn de_event_id<'de, D>(deserializer: D) -> std::result::Result<u64, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    match value {
        Value::Number(number) => number
            .as_u64()
            .ok_or_else(|| serde::de::Error::custom("event id negativo ou fracionario")),
        Value::String(text) => text
            .parse::<u64>()
            .map_err(|_| serde::de::Error::custom("event id nao e numerico")),
        Value::Null => Ok(0),
        _ => Err(serde::de::Error::custom("event id invalido")),
    }
}

/// Modelo disponivel para as sessoes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Model {
    /// Identificador exato do modelo.
    #[serde(default)]
    pub id: String,
    /// Nome exibido.
    #[serde(default)]
    pub name: String,
    /// Provedor do modelo.
    #[serde(default)]
    pub provider: String,
    /// Indica o modelo padrao.
    #[serde(default)]
    pub default_model: bool,
}

/// Plugin instalado no host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Plugin {
    /// Identificador do plugin.
    #[serde(default)]
    pub id: String,
    /// Nome exibido.
    #[serde(default)]
    pub name: String,
    /// Versao instalada.
    #[serde(default)]
    pub version: Option<String>,
    /// Descricao curta.
    #[serde(default)]
    pub description: Option<String>,
    /// Estado habilitado.
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// Skill exposta pelo host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Skill {
    /// Identificador da skill.
    #[serde(default)]
    pub id: String,
    /// Nome exibido.
    #[serde(default)]
    pub name: String,
    /// Descricao da skill.
    #[serde(default)]
    pub description: Option<String>,
    /// Origem (`builtin`, `plugin`, `workspace`, ...).
    #[serde(default)]
    pub source: Option<String>,
    /// Estado habilitado.
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// Tool exposta pelo host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Tool {
    /// Nome da tool.
    #[serde(default)]
    pub name: String,
    /// Descricao da tool.
    #[serde(default)]
    pub description: Option<String>,
    /// Schema JSON de entrada.
    #[serde(default)]
    pub input_schema: Option<Value>,
    /// Indica que a tool exige aprovacao.
    #[serde(default)]
    pub requires_approval: bool,
}

/// Resultado textual de uma execucao headless.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct HeadlessResult {
    /// Texto final produzido.
    #[serde(default)]
    pub output: String,
    /// Identificador da sessao criada, quando o hostCreated.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Motivo de fim, quando informado.
    #[serde(default)]
    pub finish_reason: Option<String>,
}

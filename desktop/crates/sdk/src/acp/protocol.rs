//! Tipos e constantes do Agent Client Protocol (ACP) versão 1.
//!
//! O ACP usa JSON-RPC 2.0 sobre stdio, com uma mensagem por linha. Este
//! modulo define apenas o vocabularyo necessario para integrar editores:
//! inicializacao, criacao de sessao, prompt, updates de output, pedido de
//! permissao e cancelamento.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Versao do protocolo suportada.
pub const PROTOCOL_VERSION: u32 = 1;

/// Metodo de inicializacao do agente.
pub const METHOD_INITIALIZE: &str = "initialize";
/// Metodo de autenticacao do agente.
pub const METHOD_AUTHENTICATE: &str = "authenticate";
/// Metodo de criacao de sessao.
pub const METHOD_SESSION_NEW: &str = "session/new";
/// Metodo de listagem de sessoes.
pub const METHOD_SESSION_LIST: &str = "session/list";
/// Metodo de retomada de sessao.
pub const METHOD_SESSION_RESUME: &str = "session/resume";
/// Metodo de fechamento de sessao.
pub const METHOD_SESSION_CLOSE: &str = "session/close";
/// Metodo de alteracao de opcao de configuracao.
pub const METHOD_SESSION_SET_CONFIG_OPTION: &str = "session/set_config_option";
/// Metodo de prompt.
pub const METHOD_SESSION_PROMPT: &str = "session/prompt";
/// Notificacao de cancelamento.
pub const METHOD_SESSION_CANCEL: &str = "session/cancel";
/// Notificacao de update de sessao (chunks de output).
pub const METHOD_SESSION_UPDATE: &str = "session/update";
/// Pedido de permissao enviado pelo agente ao cliente.
pub const METHOD_SESSION_REQUEST_PERMISSION: &str = "session/request_permission";

/// Informacoes do agente retornadas na inicializacao.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentInfo {
    /// Nome do agente.
    pub name: String,
    /// Versao do agente.
    pub version: String,
}

/// Resposta de `initialize`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResponse {
    /// Versao negociada do protocolo.
    #[serde(default)]
    pub protocol_version: u32,
    /// Identidade do agente.
    #[serde(default)]
    pub agent_info: Option<AgentInfo>,
    /// Capacidades declaradas pelo agente.
    #[serde(default)]
    pub agent_capabilities: Option<Value>,
    /// Metodos de autenticacao aceitos.
    #[serde(default)]
    pub auth_methods: Option<Value>,
}

/// Request de `initialize`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeRequest {
    /// Versao minima suportada pelo cliente.
    #[serde(default)]
    pub protocol_version: u32,
    /// Capacidades do cliente.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_capabilities: Option<Value>,
}

/// Request de `session/new`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSessionRequest {
    /// Diretorio de trabalho absoluto.
    pub cwd: String,
    /// Servidores MCP solicitados.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<Vec<Value>>,
}

/// Resposta de `session/new`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSessionResponse {
    /// Identificador da sessao criada.
    #[serde(default)]
    pub session_id: String,
    /// Opcoes de configuracao da sessao.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_options: Option<Value>,
}

/// Bloco de conteudo de prompt ACP.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ContentBlock {
    /// Texto.
    Text {
        /// Texto do bloco.
        text: String,
        /// Anotacoes opcionais.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        annotations: Option<Value>,
    },
    /// Imagem inline em base64 canonico.
    Image {
        /// Dados base64.
        data: String,
        /// MIME type.
        #[serde(rename = "mimeType")]
        mime_type: String,
        /// Nome opcional.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Link para um recurso.
    ResourceLink {
        /// URI do recurso.
        uri: String,
        /// Nome do recurso.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Audio inline (aceito por compatibilidade).
    Audio {
        /// Dados base64.
        data: String,
        /// MIME type.
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
    /// Recurso embutido (aceito por compatibilidade).
    Resource {
        /// URI do recurso.
        uri: String,
        /// Texto inline opcional.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
}

impl ContentBlock {
    /// Cria um bloco de texto.
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            annotations: None,
        }
    }

    /// Cria um bloco de imagem.
    pub fn image(data: impl Into<String>, mime_type: impl Into<String>) -> Self {
        Self::Image {
            data: data.into(),
            mime_type: mime_type.into(),
            name: None,
        }
    }
}

/// Request de `session/prompt`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptRequest {
    /// Sessao alvo.
    pub session_id: String,
    /// Blocos do prompt, em ordem.
    #[serde(default)]
    pub prompt: Vec<ContentBlock>,
}

/// Resposta de `session/prompt`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptResponse {
    /// Motivo de fim (`end_turn`, `cancelled`, `max_tokens`, ...).
    #[serde(default)]
    pub stop_reason: String,
}

/// Notificacao `session/update`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionNotification {
    /// Sessao que originou o update.
    #[serde(default)]
    pub session_id: String,
    /// Conteudo do update.
    #[serde(default)]
    pub update: SessionUpdate,
}

/// Update de sessao ACP.
///
/// O formato evolui rapido no ACP; por isso os campos conhecidos sao tipados e
/// o restante e preservado em `extra`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionUpdate {
    /// Tipo do update (`agent_message_chunk`, `tool_call`, ...).
    #[serde(rename = "sessionUpdate")]
    pub session_update: String,
    /// Mensagem associada, quando aplicavel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// Conteudo textual (chunks de output).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Value>,
    /// Campos adicionais desconhecidos.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl SessionUpdate {
    /// Cria um update de chunk de mensagem do agente.
    pub fn agent_message_chunk(text: impl Into<String>) -> Self {
        Self {
            session_update: "agent_message_chunk".to_string(),
            message_id: None,
            content: Some(serde_json::json!({ "type": "text", "text": text.into() })),
            extra: Map::new(),
        }
    }

    /// Cria um update de chunk de pensamento do agente.
    pub fn agent_thought_chunk(text: impl Into<String>) -> Self {
        Self {
            session_update: "agent_thought_chunk".to_string(),
            message_id: None,
            content: Some(serde_json::json!({ "type": "text", "text": text.into() })),
            extra: Map::new(),
        }
    }

    /// Texto do chunk, quando o update carrega conteudo textual.
    pub fn text(&self) -> Option<&str> {
        self.content
            .as_ref()
            .and_then(|value| value.get("text"))
            .and_then(|value| value.as_str())
    }
}

/// Opcao oferecida pelo agente em um pedido de permissao.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOption {
    /// Identificador da opcao.
    #[serde(default)]
    pub option_id: String,
    /// Nome exibido.
    #[serde(default)]
    pub name: String,
    /// Tipo da opcao (`allow_once`, `reject_once`, ...).
    #[serde(default)]
    pub kind: Option<String>,
}

/// Pedido de permissao enviado pelo agente.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionRequest {
    /// Sessao que espera a decisao.
    #[serde(default)]
    pub session_id: String,
    /// Chamada de tool aguardando aprovacao.
    #[serde(default)]
    pub tool_call: Option<Value>,
    /// Opcoes oferecidas.
    #[serde(default)]
    pub options: Vec<PermissionOption>,
}

/// Decisao do cliente sobre um pedido de permissao.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PermissionDecision {
    /// Permite uma unica operacao, escolhendo a opcao informada.
    AllowOnce(String),
    /// Rejeita a operacao.
    Reject,
    /// Cancela a operacao.
    Cancel,
}

impl PermissionDecision {
    /// Serializa a decisao no formato de resultado do ACP.
    pub fn to_result(&self) -> Value {
        match self {
            Self::AllowOnce(option_id) => serde_json::json!({
                "outcome": { "outcome": "selected", "optionId": option_id }
            }),
            Self::Reject => serde_json::json!({
                "outcome": { "outcome": "selected", "optionId": "reject" }
            }),
            Self::Cancel => serde_json::json!({
                "outcome": { "outcome": "cancelled" }
            }),
        }
    }
}

/// Envelope JSON-RPC de request.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    /// Versao do JSON-RPC.
    #[serde(default = "jsonrpc_version")]
    pub jsonrpc: String,
    /// Metodo chamado.
    pub method: String,
    /// Parametros.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
    /// Identificador da request.
    pub id: Value,
}

fn jsonrpc_version() -> String {
    "2.0".to_string()
}

/// Envelope JSON-RPC de notificacao.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JsonRpcNotification {
    /// Versao do JSON-RPC.
    #[serde(default = "jsonrpc_version")]
    pub jsonrpc: String,
    /// Metodo chamado.
    pub method: String,
    /// Parametros.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

/// Envelope JSON-RPC de response.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    /// Versao do JSON-RPC.
    #[serde(default = "jsonrpc_version")]
    pub jsonrpc: String,
    /// Identificador ecoado.
    pub id: Value,
    /// Resultado bem-sucedido.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// Erro retornado.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

/// Erro JSON-RPC.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonRpcError {
    /// Codigo do erro.
    pub code: i64,
    /// Mensagem do erro.
    #[serde(default)]
    pub message: String,
    /// Dados adicionais.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

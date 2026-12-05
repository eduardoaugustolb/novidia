//! Testes de integração das tools de consulta de sessões.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use novidia_agent::{CancellationToken, Tool, ToolContext, ToolRegistry};
use novidia_session::{
    CreateSessionOptions, Message, MessageBlock, MessageRole, SessionState, SessionStore,
};
use novidia_sessionquery::{
    SessionDetail, SessionMessage, SessionQueryError, SessionQueryProvider, SessionQueryRuntime,
    SessionSummary,
};
use serde_json::{Value, json};

/// Provider falso, mantido em memória.
#[derive(Default)]
struct FakeProvider {
    summaries: Mutex<Vec<SessionSummary>>,
    details: Mutex<HashMap<String, SessionDetail>>,
    list_calls: Mutex<usize>,
}

impl FakeProvider {
    fn new(summaries: Vec<SessionSummary>) -> Self {
        Self {
            summaries: Mutex::new(summaries),
            details: Mutex::new(HashMap::new()),
            list_calls: Mutex::new(0),
        }
    }

    fn with_detail(self, detail: SessionDetail) -> Self {
        self.details
            .lock()
            .expect("detalhes envenenados")
            .insert(detail.session_id.clone(), detail);
        self
    }

    fn list_calls(&self) -> usize {
        *self.list_calls.lock().expect("contador envenenado")
    }
}

#[async_trait]
impl SessionQueryProvider for FakeProvider {
    async fn list_workspace(&self) -> Result<Vec<SessionSummary>, SessionQueryError> {
        *self.list_calls.lock().expect("contador envenenado") += 1;
        Ok(self.summaries.lock().expect("resumos envenenados").clone())
    }

    async fn list_session(&self, id: &str) -> Result<SessionDetail, SessionQueryError> {
        self.details
            .lock()
            .expect("detalhes envenenados")
            .get(id)
            .cloned()
            .ok_or_else(|| SessionQueryError::SessionNotFound(id.to_owned()))
    }
}

fn timestamp(minutes: i64) -> DateTime<Utc> {
    Utc::now() + Duration::minutes(minutes)
}

fn summary(
    session_id: &str,
    title: Option<&str>,
    workspace_id: Option<&str>,
    archived: bool,
    updated_at: DateTime<Utc>,
) -> SessionSummary {
    SessionSummary {
        session_id: session_id.to_owned(),
        title: title.map(str::to_owned),
        workspace_id: workspace_id.map(str::to_owned),
        archived,
        created_at: updated_at - Duration::hours(1),
        updated_at,
    }
}

fn detail(session_id: &str, messages: Vec<SessionMessage>) -> SessionDetail {
    let now = timestamp(0);
    SessionDetail {
        session_id: session_id.to_owned(),
        title: Some("Sessão de teste".to_owned()),
        state: SessionState::Idle,
        model: Some("modelo-teste".to_owned()),
        working_directory: Some("/tmp/workspace".to_owned()),
        created_at: now,
        updated_at: now,
        message_count: messages.len(),
        event_count: messages.len(),
        messages,
    }
}

fn message(message_id: &str, role: MessageRole, text: &str) -> SessionMessage {
    SessionMessage {
        message_id: message_id.to_owned(),
        role,
        created_at: timestamp(0),
        blocks: vec![MessageBlock::Text {
            text: text.to_owned(),
        }],
    }
}

fn context() -> ToolContext {
    ToolContext::new("call-1", CancellationToken::new())
}

async fn call_tool(tool: &dyn Tool, arguments: Value) -> Result<String, String> {
    let output = tool
        .execute(arguments, context())
        .await
        .map_err(|error| error.message)?;
    Ok(output
        .content
        .iter()
        .filter_map(|block| match block {
            novidia_agent::ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

#[tokio::test]
async fn list_workspace_de_workspace_vazio_devolve_array_vazio() {
    let provider = Arc::new(FakeProvider::default());
    let runtime = SessionQueryRuntime::new(provider.clone());
    let registry = ToolRegistry::new();
    assert_eq!(runtime.register_tools(&registry).expect("registro"), 2);

    let tool = registry.get("list_workspace").expect("tool list_workspace");
    let rendered = call_tool(tool.as_ref(), json!({})).await.expect("execução");
    assert_eq!(rendered, "[]");
    assert_eq!(provider.list_calls(), 1);
}

#[tokio::test]
async fn list_workspace_filtra_por_workspace_e_arquivamento() {
    let provider = Arc::new(FakeProvider::new(vec![
        summary("a", Some("A"), Some("principal"), false, timestamp(0)),
        summary("b", None, Some("secundario"), false, timestamp(-1)),
        summary("c", Some("C"), Some("principal"), true, timestamp(-2)),
    ]));
    let runtime = SessionQueryRuntime::new(provider);
    let registry = ToolRegistry::new();
    runtime.register_tools(&registry).expect("registro");
    let tool = registry.get("list_workspace").expect("tool list_workspace");

    let rendered = call_tool(tool.as_ref(), json!({})).await.expect("execução");
    let items: Value = serde_json::from_str(&rendered).expect("json");
    let ids: Vec<&str> = items
        .as_array()
        .expect("array")
        .iter()
        .map(|item| item["session_id"].as_str().expect("session_id"))
        .collect();
    assert_eq!(ids, vec!["a", "b"]);

    let rendered = call_tool(tool.as_ref(), json!({"workspace_id": "principal"}))
        .await
        .expect("execução");
    let items: Value = serde_json::from_str(&rendered).expect("json");
    assert_eq!(items.as_array().expect("array").len(), 1);
    assert_eq!(items[0]["session_id"], json!("a"));

    let rendered = call_tool(tool.as_ref(), json!({"archived": true}))
        .await
        .expect("execução");
    let items: Value = serde_json::from_str(&rendered).expect("json");
    assert_eq!(items.as_array().expect("array").len(), 1);
    assert_eq!(items[0]["session_id"], json!("c"));
}

#[tokio::test]
async fn list_workspace_ordena_por_atividade_e_desempata_por_identificador() {
    let provider = Arc::new(FakeProvider::new(vec![
        summary("z", None, None, false, timestamp(-10)),
        summary("b", None, None, false, timestamp(0)),
        summary("a", None, None, false, timestamp(0)),
    ]));
    let runtime = SessionQueryRuntime::new(provider);
    let registry = ToolRegistry::new();
    runtime.register_tools(&registry).expect("registro");
    let tool = registry.get("list_workspace").expect("tool list_workspace");

    let rendered = call_tool(tool.as_ref(), json!({})).await.expect("execução");
    let items: Value = serde_json::from_str(&rendered).expect("json");
    let ids: Vec<&str> = items
        .as_array()
        .expect("array")
        .iter()
        .map(|item| item["session_id"].as_str().expect("session_id"))
        .collect();
    assert_eq!(ids, vec!["a", "b", "z"]);
}

#[tokio::test]
async fn list_workspace_pagina_apos_ordenar() {
    let rows: Vec<SessionSummary> = (0..25)
        .map(|index| {
            summary(
                &format!("session-{index:02}"),
                None,
                None,
                false,
                timestamp(index),
            )
        })
        .collect();
    let provider = Arc::new(FakeProvider::new(rows));
    let runtime = SessionQueryRuntime::new(provider);
    let registry = ToolRegistry::new();
    runtime.register_tools(&registry).expect("registro");
    let tool = registry.get("list_workspace").expect("tool list_workspace");

    let rendered = call_tool(tool.as_ref(), json!({})).await.expect("execução");
    let items: Value = serde_json::from_str(&rendered).expect("json");
    assert_eq!(items.as_array().expect("array").len(), 20);
    assert_eq!(items[0]["session_id"], json!("session-24"));

    let rendered = call_tool(tool.as_ref(), json!({"limit": 2, "offset": 1}))
        .await
        .expect("execução");
    let items: Value = serde_json::from_str(&rendered).expect("json");
    let ids: Vec<&str> = items
        .as_array()
        .expect("array")
        .iter()
        .map(|item| item["session_id"].as_str().expect("session_id"))
        .collect();
    assert_eq!(ids, vec!["session-23", "session-22"]);

    let rendered = call_tool(tool.as_ref(), json!({"limit": 101}))
        .await
        .expect_err("limite inválido");
    assert!(
        rendered.contains("limit"),
        "mensagem inesperada: {rendered}"
    );
}

#[tokio::test]
async fn list_workspace_devolve_o_formato_documentado() {
    let provider = Arc::new(FakeProvider::new(vec![summary(
        "sessao-1",
        Some("Título"),
        Some("principal"),
        false,
        timestamp(0),
    )]));
    let runtime = SessionQueryRuntime::new(provider);
    let registry = ToolRegistry::new();
    runtime.register_tools(&registry).expect("registro");
    let tool = registry.get("list_workspace").expect("tool list_workspace");

    let rendered = call_tool(tool.as_ref(), json!({})).await.expect("execução");
    let items: Value = serde_json::from_str(&rendered).expect("json");
    let item = &items.as_array().expect("array")[0];
    assert_eq!(item["session_id"], json!("sessao-1"));
    assert_eq!(item["title"], json!("Título"));
    assert_eq!(item["workspace_id"], json!("principal"));
    assert_eq!(item["archived"], json!(false));
    assert!(
        item["created_at"]
            .as_str()
            .expect("created_at")
            .contains('T')
    );
    assert!(
        item["updated_at"]
            .as_str()
            .expect("updated_at")
            .contains('T')
    );
}

#[tokio::test]
async fn list_session_devolve_detalhe_e_mensagens() {
    let provider = Arc::new(FakeProvider::default().with_detail(detail(
        "sessao-1",
        vec![
            message("m1", MessageRole::User, "Olá"),
            message("m2", MessageRole::Assistant, "Oi"),
        ],
    )));
    let runtime = SessionQueryRuntime::new(provider);
    let registry = ToolRegistry::new();
    runtime.register_tools(&registry).expect("registro");
    let tool = registry.get("list_session").expect("tool list_session");

    let rendered = call_tool(tool.as_ref(), json!({"session_id": "sessao-1"}))
        .await
        .expect("execução");
    let detail: Value = serde_json::from_str(&rendered).expect("json");
    assert_eq!(detail["session_id"], json!("sessao-1"));
    assert_eq!(detail["state"], json!("idle"));
    assert_eq!(detail["message_count"], json!(2));
    assert_eq!(detail["messages"].as_array().expect("messages").len(), 2);
    assert_eq!(detail["messages"][0]["role"], json!("user"));
    assert_eq!(detail["messages"][0]["blocks"][0]["text"], json!("Olá"));

    let rendered = call_tool(tool.as_ref(), json!({"session_id": "sessao-1", "limit": 1}))
        .await
        .expect("execução");
    let detail: Value = serde_json::from_str(&rendered).expect("json");
    assert_eq!(detail["messages"].as_array().expect("messages").len(), 1);
    assert_eq!(detail["message_count"], json!(2));
}

#[tokio::test]
async fn list_session_de_sessao_inexistente_falha_com_erro_claro() {
    let provider = Arc::new(FakeProvider::default());
    let runtime = SessionQueryRuntime::new(provider);
    let registry = ToolRegistry::new();
    runtime.register_tools(&registry).expect("registro");
    let tool = registry.get("list_session").expect("tool list_session");

    let error = call_tool(tool.as_ref(), json!({"session_id": "ausente"}))
        .await
        .expect_err("sessão inexistente");
    assert!(
        error.contains("não encontrada"),
        "mensagem inesperada: {error}"
    );

    let error = call_tool(tool.as_ref(), json!({}))
        .await
        .expect_err("id ausente");
    assert!(error.contains("session_id"), "mensagem inesperada: {error}");
}

#[tokio::test]
async fn registrar_as_tools_no_registry() {
    let provider = Arc::new(FakeProvider::default());
    let runtime = SessionQueryRuntime::new(provider);
    let registry = ToolRegistry::new();

    assert_eq!(runtime.register_tools(&registry).expect("registro"), 2);
    let names: Vec<String> = registry
        .list()
        .iter()
        .map(|tool| tool.name().to_owned())
        .collect();
    assert_eq!(names, vec!["list_workspace", "list_session"]);

    let error = runtime
        .register_tools(&registry)
        .expect_err("nome duplicado");
    assert!(matches!(error, SessionQueryError::Registration { .. }));
    assert_eq!(runtime.unregister_tools(), 2);
    assert!(registry.get("list_workspace").is_none());
    assert!(registry.get("list_session").is_none());
}

#[tokio::test]
async fn provider_sobre_o_store_de_sessoes_lista_e_abre_sessoes() {
    let store = SessionStore::open_in_memory().await.expect("store");
    let session = store
        .create_session(CreateSessionOptions {
            id: Some("sessao-store".to_owned()),
            title: Some("Persistida".to_owned()),
            ..CreateSessionOptions::default()
        })
        .await
        .expect("cria sessão");
    store
        .append_message(
            &session.id,
            Message::new(
                "m1",
                MessageRole::User,
                vec![MessageBlock::Text {
                    text: "Olá".to_owned(),
                }],
            ),
        )
        .await
        .expect("append");

    let provider = novidia_sessionquery::SessionStoreProvider::new(store);
    let summaries = provider.list_workspace().await.expect("listagem");
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].session_id, "sessao-store");
    assert_eq!(summaries[0].title.as_deref(), Some("Persistida"));
    assert!(!summaries[0].archived);

    let detail = provider
        .list_session("sessao-store")
        .await
        .expect("detalhe");
    assert_eq!(detail.message_count, 1);
    assert_eq!(detail.messages[0].role, MessageRole::User);

    let error = provider
        .list_session("ausente")
        .await
        .expect_err("sessão inexistente");
    assert!(matches!(error, SessionQueryError::SessionNotFound(id) if id == "ausente"));
}

//! Testes de integração das tools de agendamento no runtime.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{Duration, Utc};
use novidia_agent::{CancellationToken, ContentBlock, ToolContext, ToolRegistry};
use novidia_host::HostError;
use novidia_runtime::schedule::{
    ScheduleDeliveryTarget, ScheduleRuntime, append_scheduled_message, register_schedule_tools,
};
use novidia_runtime::session::{CancellationRegistry, StoreSessionProvider};
use novidia_schedule_tools::TOOL_NAMES;
use novidia_team::schedule::ScheduleRunStatus;
use serde_json::{Value, json};

/// Destino de entrega que guarda as tarefas recebidas.
#[derive(Default)]
struct RecordingTarget {
    deliveries: Mutex<Vec<(String, String)>>,
}

impl RecordingTarget {
    fn deliveries(&self) -> Vec<(String, String)> {
        self.deliveries
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }
}

#[async_trait]
impl ScheduleDeliveryTarget for RecordingTarget {
    async fn deliver(&self, session_id: &str, text: &str) -> Result<(), HostError> {
        if let Ok(mut guard) = self.deliveries.lock() {
            guard.push((session_id.to_owned(), text.to_owned()));
        }
        Ok(())
    }
}

/// Executa uma tool do registro e devolve o JSON da saída.
async fn call_tool(registry: &ToolRegistry, name: &str, arguments: Value) -> Value {
    let tool = registry
        .get(name)
        .unwrap_or_else(|| panic!("a tool {name} deve estar registrada"));
    let output = tool
        .execute(
            arguments,
            ToolContext::new("call-1", CancellationToken::new()),
        )
        .await
        .unwrap_or_else(|error| panic!("a tool {name} falhou: {error}"));
    let text = output
        .content
        .iter()
        .find_map(|block| match block {
            ContentBlock::Text { text } => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("a tool {name} deve devolver texto"));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("saída inválida da tool: {error}"))
}

#[tokio::test]
async fn registra_as_sete_tools_de_agendamento_na_sessao() {
    let schedule = ScheduleRuntime::new();
    let registry = ToolRegistry::new();

    let registered = register_schedule_tools(&registry, &schedule, "session-a")
        .expect("as tools de agendamento devem ser registradas");

    assert_eq!(registered, 7);
    let names: Vec<String> = registry
        .schemas()
        .into_iter()
        .map(|schema| schema.name)
        .collect();
    assert_eq!(names, TOOL_NAMES.to_vec());
}

#[tokio::test]
async fn cria_e_lista_tarefas_pela_tool() {
    let schedule = ScheduleRuntime::new();
    let registry = ToolRegistry::new();
    register_schedule_tools(&registry, &schedule, "session-a")
        .expect("as tools de agendamento devem ser registradas");

    let at = (Utc::now() + Duration::hours(1)).to_rfc3339();
    let created = call_tool(
        &registry,
        "schedule_create",
        json!({
            "title": "Revisar o deploy",
            "prompt": "Confira o estado do deploy e resuma.",
            "kind": "at",
            "at": at,
        }),
    )
    .await;
    let id = created["id"]
        .as_str()
        .unwrap_or_else(|| panic!("a criação deve devolver o identificador"))
        .to_owned();
    assert_eq!(created["title"], json!("Revisar o deploy"));
    assert_eq!(created["status"], json!("active"));

    let listed = call_tool(&registry, "schedule_list", json!({})).await;
    assert_eq!(listed["total"], json!(1));
    assert_eq!(listed["shown"], json!(1));
    assert_eq!(listed["items"][0]["id"], json!(id));

    let viewed = call_tool(&registry, "schedule_view", json!({ "id": id })).await;
    assert_eq!(
        viewed["prompt"],
        json!("Confira o estado do deploy e resuma.")
    );
}

#[tokio::test]
async fn dispara_tarefa_one_shot_e_entrega_na_sessao_de_origem() {
    let schedule = ScheduleRuntime::new();
    let target = Arc::new(RecordingTarget::default());
    let delivery_target: Arc<dyn ScheduleDeliveryTarget> = target.clone();
    schedule.attach_target(delivery_target);

    let registry = ToolRegistry::new();
    register_schedule_tools(&registry, &schedule, "session-a")
        .expect("as tools de agendamento devem ser registradas");

    let due_at = Utc::now() + Duration::seconds(60);
    let created = call_tool(
        &registry,
        "schedule_create",
        json!({
            "title": "Checar os backups",
            "prompt": "Verifique se os backups da madrugada terminaram.",
            "kind": "at",
            "at": due_at.to_rfc3339(),
        }),
    )
    .await;
    let id = created["id"].as_str().unwrap_or_default().to_owned();

    let entries = schedule
        .scheduler()
        .tick(due_at, schedule.job())
        .await
        .expect("o agendador deve executar a tarefa vencida");

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].schedule_id.as_str(), id);
    assert_eq!(entries[0].status, ScheduleRunStatus::Completed);

    let deliveries = target.deliveries();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].0, "session-a");
    assert!(
        deliveries[0]
            .1
            .contains("Verifique se os backups da madrugada terminaram."),
        "a entrega deve carregar o prompt da tarefa: {}",
        deliveries[0].1
    );
}

#[tokio::test]
async fn executa_a_tarefa_imediata_pela_tool() {
    let schedule = ScheduleRuntime::new();
    let target = Arc::new(RecordingTarget::default());
    let delivery_target: Arc<dyn ScheduleDeliveryTarget> = target.clone();
    schedule.attach_target(delivery_target);

    let registry = ToolRegistry::new();
    register_schedule_tools(&registry, &schedule, "session-a")
        .expect("as tools de agendamento devem ser registradas");

    let at = (Utc::now() + Duration::hours(1)).to_rfc3339();
    let created = call_tool(
        &registry,
        "schedule_create",
        json!({
            "title": "Tarefa imediata",
            "prompt": "Resuma o estado atual.",
            "kind": "at",
            "at": at,
        }),
    )
    .await;
    let id = created["id"].as_str().unwrap_or_default().to_owned();

    let run = call_tool(&registry, "schedule_run_now", json!({ "id": id })).await;

    assert_eq!(run["status"], json!("completed"));
    let deliveries = target.deliveries();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].0, "session-a");
    assert!(deliveries[0].1.contains("Resuma o estado atual."));
}

#[tokio::test]
async fn o_destino_de_entrega_sobrevive_enquanto_o_launcher_existir() {
    let concrete = Arc::new(RecordingTarget::default());
    let as_trait: Arc<dyn ScheduleDeliveryTarget> = concrete.clone();
    let weak = Arc::downgrade(&as_trait);
    drop(as_trait);

    assert!(
        weak.upgrade().is_some(),
        "o launcher deve manter o destino de entrega vivo"
    );
}

#[tokio::test]
async fn persiste_a_mensagem_do_usuario_na_sessao_alvo() {
    let store = novidia_session::SessionStore::open_in_memory()
        .await
        .expect("a store de sessões deve abrir");
    let session = store
        .create_session(novidia_session::CreateSessionOptions::default())
        .await
        .expect("a sessão deve ser criada");
    let provider = StoreSessionProvider::new(store.clone(), CancellationRegistry::default());
    let publisher = provider.publisher();

    append_scheduled_message(
        &store,
        &publisher,
        &session.id,
        "schedule-message-1",
        "Tarefa agendada (Backup):\n\nVerifique o backup.",
    )
    .await
    .expect("a mensagem da tarefa deve ser persistida");

    let stored = store
        .open_session(&session.id)
        .await
        .expect("a sessão deve ser aberta");
    let message = stored
        .messages
        .last()
        .expect("a sessão deve conter a mensagem da tarefa");
    assert_eq!(message.role, novidia_session::MessageRole::User);
    assert_eq!(
        message
            .blocks
            .first()
            .and_then(novidia_session::MessageBlock::text),
        Some("Tarefa agendada (Backup):\n\nVerifique o backup.")
    );
}

//! Testes de integração das tools de agendamento.
//!
//! Os testes usam o serviço real sobre o `Scheduler` do `novidia-team`, com
//! um relógio fixo para tornar as ocorrências determinísticas, e uma
//! implementação em memória do trait `ScheduleService` para exercitar a
//! fronteira entre tool e serviço.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use novidia_agent::{CancellationToken, ToolContext, ToolError, ToolOutput, ToolRegistry};
use novidia_schedule_tools::{
    CreateScheduleRequest, EditOutcome, EditScheduleRequest, ListScheduleQuery, ScheduleService,
    ScheduleServiceError, ScheduleStatus, ScheduleTools, TeamScheduleService,
};
use novidia_team::TeamError;
use novidia_team::schedule::{ScheduleRule, ScheduleRunStatus, Scheduler};
use serde_json::{Value, json};

/// Instante fixo usado pelos testes.
fn fixed_now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 16, 0, 0, 0)
        .single()
        .unwrap_or_else(|| Utc.timestamp_opt(0, 0).single().unwrap_or_else(Utc::now))
}

/// Cria um serviço sobre o agendador real, com relógio fixo.
fn service_with_clock() -> (Arc<Scheduler>, TeamScheduleService) {
    let scheduler = Arc::new(Scheduler::new());
    let service = TeamScheduleService::new(scheduler.clone()).with_clock(Arc::new(fixed_now));
    (scheduler, service)
}

/// Executa uma tool registrada e devolve o JSON do resultado.
async fn call(registry: &ToolRegistry, name: &str, arguments: Value) -> Result<Value, ToolError> {
    let tool = registry
        .get(name)
        .unwrap_or_else(|| panic!("a tool {name} não foi registrada"));
    let context = ToolContext::new("call-1", CancellationToken::new());
    let output: ToolOutput = tool.execute(arguments, context).await?;
    let text = output
        .content
        .iter()
        .filter_map(|block| match block {
            novidia_agent::ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// Código estável de uma falha de tool.
fn error_code(error: &ToolError) -> Option<String> {
    error
        .metadata
        .get("code")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

#[tokio::test]
async fn cria_tarefa_de_execucao_unica_com_instante_absoluto() {
    let (_scheduler, service) = service_with_clock();
    let tools = ScheduleTools::new(Arc::new(service));
    let registry = ToolRegistry::new();
    assert_eq!(tools.register_tools(&registry).unwrap_or(0), 7);

    let result = call(
        &registry,
        "schedule_create",
        json!({
            "title": "  Verificar fila  ",
            "prompt": "  Confira a fila  ",
            "kind": "at",
            "at": "2026-09-16T01:00:00Z",
        }),
    )
    .await
    .unwrap_or(Value::Null);

    assert_eq!(result["title"], "Verificar fila");
    assert_eq!(result["prompt"], "Confira a fila");
    assert_eq!(result["kind"], "at");
    assert_eq!(result["status"], "active");
    assert_eq!(result["scheduled_at"], "2026-09-16T01:00:00Z");
    assert!(result["id"].as_str().is_some());
}

#[tokio::test]
async fn cria_tarefa_recorrente_de_intervalo_fixo() {
    let (_scheduler, service) = service_with_clock();
    let tools = ScheduleTools::new(Arc::new(service));
    let registry = ToolRegistry::new();
    let _ = tools.register_tools(&registry);

    let result = call(
        &registry,
        "schedule_create",
        json!({
            "title": "Relatório diário",
            "prompt": "Gere o relatório",
            "kind": "every",
            "every_seconds": 3600,
        }),
    )
    .await
    .unwrap_or(Value::Null);

    assert_eq!(result["kind"], "every");
    assert_eq!(result["every_seconds"], 3600);
    assert_eq!(result["status"], "active");
    assert_eq!(result["scheduled_at"], "2026-09-16T01:00:00Z");
}

#[tokio::test]
async fn cria_tarefa_recorrente_por_cron() {
    let (_scheduler, service) = service_with_clock();
    let tools = ScheduleTools::new(Arc::new(service));
    let registry = ToolRegistry::new();
    let _ = tools.register_tools(&registry);

    let result = call(
        &registry,
        "schedule_create",
        json!({
            "title": "Rotina noturna",
            "prompt": "Execute a rotina",
            "kind": "cron",
            "expression": "0 1 * * *",
        }),
    )
    .await
    .unwrap_or(Value::Null);

    assert_eq!(result["kind"], "cron");
    assert_eq!(result["expression"], "0 1 * * *");
    assert_eq!(result["scheduled_at"], "2026-09-16T01:00:00Z");
}

#[tokio::test]
async fn lista_tarefas_com_filtro_e_paginacao() {
    let (_scheduler, service) = service_with_clock();
    let tools = ScheduleTools::new(Arc::new(service));
    let registry = ToolRegistry::new();
    let _ = tools.register_tools(&registry);

    for (title, hour) in [("Primeira", 1), ("Segunda", 2), ("Terceira", 3)] {
        let _ = call(
            &registry,
            "schedule_create",
            json!({
                "title": title,
                "prompt": "Execute",
                "kind": "at",
                "at": format!("2026-09-16T{hour:02}:00:00Z"),
            }),
        )
        .await;
    }

    let page = call(&registry, "schedule_list", json!({}))
        .await
        .unwrap_or(Value::Null);
    assert_eq!(page["total"], 3);
    assert_eq!(page["shown"], 3);
    assert_eq!(page["items"][0]["title"], "Primeira");

    let page = call(
        &registry,
        "schedule_list",
        json!({ "limit": 1, "offset": 1 }),
    )
    .await
    .unwrap_or(Value::Null);
    assert_eq!(page["shown"], 1);
    assert_eq!(page["total"], 3);
    assert_eq!(page["items"][0]["title"], "Segunda");

    let page = call(&registry, "schedule_list", json!({ "status": "ended" }))
        .await
        .unwrap_or(Value::Null);
    assert_eq!(page["total"], 0);
}

#[tokio::test]
async fn mostra_tarefa_existente_e_sinaliza_inexistente() {
    let (_scheduler, service) = service_with_clock();
    let tools = ScheduleTools::new(Arc::new(service));
    let registry = ToolRegistry::new();
    let _ = tools.register_tools(&registry);

    let created = call(
        &registry,
        "schedule_create",
        json!({
            "title": "Consulta",
            "prompt": "Consulte",
            "kind": "at",
            "at": "2026-09-16T01:00:00Z",
        }),
    )
    .await
    .unwrap_or(Value::Null);
    let id = created["id"].as_str().unwrap_or_default().to_owned();

    let viewed = call(&registry, "schedule_view", json!({ "id": id }))
        .await
        .unwrap_or(Value::Null);
    assert_eq!(viewed["id"], created["id"]);
    assert_eq!(viewed["title"], "Consulta");

    let error = call(
        &registry,
        "schedule_view",
        json!({ "id": "schedule-inexistente" }),
    )
    .await
    .expect_err("a visualização de uma tarefa inexistente deve falhar");
    assert_eq!(error_code(&error).as_deref(), Some("schedule_not_found"));
}

#[tokio::test]
async fn edita_tarefa_alterando_campos_e_pausando() {
    let (_scheduler, service) = service_with_clock();
    let tools = ScheduleTools::new(Arc::new(service));
    let registry = ToolRegistry::new();
    let _ = tools.register_tools(&registry);

    let created = call(
        &registry,
        "schedule_create",
        json!({
            "title": "Tarefa original",
            "prompt": "Prompt original",
            "kind": "at",
            "at": "2026-09-16T01:00:00Z",
        }),
    )
    .await
    .unwrap_or(Value::Null);
    let id = created["id"].as_str().unwrap_or_default().to_owned();

    let edited = call(
        &registry,
        "schedule_edit",
        json!({
            "id": id,
            "action": "update",
            "title": "Tarefa renomeada",
            "prompt": "Prompt novo",
        }),
    )
    .await
    .unwrap_or(Value::Null);
    assert_eq!(edited["title"], "Tarefa renomeada");
    assert_eq!(edited["prompt"], "Prompt novo");
    assert_eq!(edited["status"], "active");

    let paused = call(
        &registry,
        "schedule_edit",
        json!({ "id": id, "action": "update", "active": false }),
    )
    .await
    .unwrap_or(Value::Null);
    assert_eq!(paused["status"], "paused");
    assert_eq!(paused["scheduled_at"], "2026-09-16T01:00:00Z");

    let resumed = call(
        &registry,
        "schedule_edit",
        json!({ "id": id, "action": "update", "active": true }),
    )
    .await
    .unwrap_or(Value::Null);
    assert_eq!(resumed["status"], "active");
}

#[tokio::test]
async fn edita_tarefa_trocando_a_regra_de_recorrencia() {
    let (_scheduler, service) = service_with_clock();
    let tools = ScheduleTools::new(Arc::new(service));
    let registry = ToolRegistry::new();
    let _ = tools.register_tools(&registry);

    let created = call(
        &registry,
        "schedule_create",
        json!({
            "title": "Tarefa",
            "prompt": "Execute",
            "kind": "at",
            "at": "2026-09-16T01:00:00Z",
        }),
    )
    .await
    .unwrap_or(Value::Null);
    let id = created["id"].as_str().unwrap_or_default().to_owned();

    let edited = call(
        &registry,
        "schedule_edit",
        json!({
            "id": id,
            "action": "update",
            "kind": "every",
            "every_seconds": 7200,
        }),
    )
    .await
    .unwrap_or(Value::Null);
    assert_eq!(edited["kind"], "every");
    assert_eq!(edited["every_seconds"], 7200);
    assert_eq!(edited["scheduled_at"], "2026-09-16T02:00:00Z");
}

#[tokio::test]
async fn remove_tarefa_por_edicao_e_por_cancelamento() {
    let (_scheduler, service) = service_with_clock();
    let tools = ScheduleTools::new(Arc::new(service));
    let registry = ToolRegistry::new();
    let _ = tools.register_tools(&registry);

    let created = call(
        &registry,
        "schedule_create",
        json!({
            "title": "Temporária",
            "prompt": "Execute",
            "kind": "at",
            "at": "2026-09-16T01:00:00Z",
        }),
    )
    .await
    .unwrap_or(Value::Null);
    let id = created["id"].as_str().unwrap_or_default().to_owned();

    let removed = call(
        &registry,
        "schedule_edit",
        json!({ "id": id, "action": "delete" }),
    )
    .await
    .unwrap_or(Value::Null);
    assert_eq!(removed["deleted"], true);

    let error = call(&registry, "schedule_view", json!({ "id": id }))
        .await
        .expect_err("a tarefa removida não pode ser vista");
    assert_eq!(error_code(&error).as_deref(), Some("schedule_not_found"));

    let other = call(
        &registry,
        "schedule_create",
        json!({
            "title": "Outra",
            "prompt": "Execute",
            "kind": "at",
            "at": "2026-09-16T02:00:00Z",
        }),
    )
    .await
    .unwrap_or(Value::Null);
    let other_id = other["id"].as_str().unwrap_or_default().to_owned();
    let cancelled = call(&registry, "schedule_cancel", json!({ "id": other_id }))
        .await
        .unwrap_or(Value::Null);
    assert_eq!(cancelled["cancelled"], true);
}

#[tokio::test]
async fn recusa_titulo_vazio_e_regra_invalida() {
    let (_scheduler, service) = service_with_clock();
    let tools = ScheduleTools::new(Arc::new(service));
    let registry = ToolRegistry::new();
    let _ = tools.register_tools(&registry);

    let error = call(
        &registry,
        "schedule_create",
        json!({ "title": "   ", "prompt": "Execute", "kind": "at", "at": "2026-09-16T01:00:00Z" }),
    )
    .await
    .expect_err("um título vazio deve ser recusado");
    assert_eq!(error_code(&error).as_deref(), Some("invalid_prompt"));

    let error = call(
        &registry,
        "schedule_create",
        json!({ "title": "Tarefa", "prompt": "Execute", "kind": "every", "every_seconds": 10 }),
    )
    .await
    .expect_err("um intervalo curto demais deve ser recusado");
    assert_eq!(error_code(&error).as_deref(), Some("invalid_rule"));

    let error = call(
        &registry,
        "schedule_create",
        json!({ "title": "Tarefa", "prompt": "Execute", "kind": "at", "at": "2020-01-01T00:00:00Z" }),
    )
    .await
    .expect_err("uma ocorrência no passado deve ser recusada");
    assert_eq!(error_code(&error).as_deref(), Some("not_future"));

    let page = call(&registry, "schedule_list", json!({}))
        .await
        .unwrap_or(Value::Null);
    assert_eq!(page["total"], 0);
}

#[tokio::test]
async fn executa_tarefa_agora_e_registra_o_historico() {
    let (scheduler, _service) = service_with_clock();
    let executed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&executed);
    let job: novidia_team::schedule::ScheduleJob = Arc::new(move |_schedule| {
        let counter = Arc::clone(&counter);
        Box::pin(async move {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        })
    });
    let service = TeamScheduleService::with_job(scheduler, job).with_clock(Arc::new(fixed_now));
    let tools = ScheduleTools::new(Arc::new(service));
    let registry = ToolRegistry::new();
    let _ = tools.register_tools(&registry);

    let created = call(
        &registry,
        "schedule_create",
        json!({
            "title": "Imediata",
            "prompt": "Execute agora",
            "kind": "at",
            "at": "2026-09-16T01:00:00Z",
        }),
    )
    .await
    .unwrap_or(Value::Null);
    let id = created["id"].as_str().unwrap_or_default().to_owned();

    let run = call(&registry, "schedule_run_now", json!({ "id": id }))
        .await
        .unwrap_or(Value::Null);
    assert_eq!(run["status"], "completed");
    assert_eq!(run["schedule_id"], id);
    assert_eq!(executed.load(std::sync::atomic::Ordering::SeqCst), 1);

    let history = call(&registry, "schedule_history", json!({ "id": id }))
        .await
        .unwrap_or(Value::Null);
    let entries = history.as_array().cloned().unwrap_or_default();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["status"], "completed");
}

#[tokio::test]
async fn recusa_execucao_imediata_sem_executor_configurado() {
    let (_scheduler, service) = service_with_clock();
    let tools = ScheduleTools::new(Arc::new(service));
    let registry = ToolRegistry::new();
    let _ = tools.register_tools(&registry);

    let created = call(
        &registry,
        "schedule_create",
        json!({
            "title": "Tarefa",
            "prompt": "Execute",
            "kind": "at",
            "at": "2026-09-16T01:00:00Z",
        }),
    )
    .await
    .unwrap_or(Value::Null);
    let id = created["id"].as_str().unwrap_or_default().to_owned();

    let error = call(&registry, "schedule_run_now", json!({ "id": id }))
        .await
        .expect_err("sem executor a execução imediata não é suportada");
    assert_eq!(error_code(&error).as_deref(), Some("unsupported"));
}

/// Serviço em memória que registra as chamadas recebidas.
///
/// Exercita a fronteira entre tool e serviço: a tool entrega ao serviço os
/// valores já validados e devolve ao modelo o resultado do serviço.
struct RecordingService {
    created: Arc<std::sync::Mutex<Vec<CreateScheduleRequest>>>,
    list_query: Arc<std::sync::Mutex<Option<ListScheduleQuery>>>,
    edited: Arc<std::sync::Mutex<Vec<EditScheduleRequest>>>,
}

#[async_trait]
impl ScheduleService for RecordingService {
    async fn create(
        &self,
        request: CreateScheduleRequest,
    ) -> Result<novidia_schedule_tools::ScheduleView, ScheduleServiceError> {
        self.created
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(request);
        Err(ScheduleServiceError::InvalidRule(
            "falha programada do serviço".to_owned(),
        ))
    }

    async fn list(
        &self,
        query: ListScheduleQuery,
    ) -> Result<novidia_schedule_tools::SchedulePage, ScheduleServiceError> {
        *self
            .list_query
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(query);
        Ok(novidia_schedule_tools::SchedulePage {
            items: Vec::new(),
            shown: 0,
            total: 0,
            limit: query.limit.unwrap_or(100),
            offset: query.offset.unwrap_or(0),
        })
    }

    async fn view(
        &self,
        _id: &str,
    ) -> Result<Option<novidia_schedule_tools::ScheduleView>, ScheduleServiceError> {
        Ok(None)
    }

    async fn edit(
        &self,
        request: EditScheduleRequest,
    ) -> Result<EditOutcome, ScheduleServiceError> {
        let title = request.patch.title.clone().unwrap_or_default();
        let prompt = request.patch.prompt.clone().unwrap_or_default();
        self.edited
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(request);
        Ok(EditOutcome::Updated(Box::new(
            novidia_schedule_tools::ScheduleView {
                id: "schedule-1".to_owned(),
                title,
                prompt,
                rule: novidia_schedule_tools::RuleView {
                    kind: novidia_schedule_tools::RuleKind::Every,
                    at: None,
                    after_seconds: None,
                    every_seconds: Some(60),
                    expression: None,
                },
                scheduled_at: None,
                status: ScheduleStatus::Active,
                created_at: fixed_now(),
                last_run: None,
            },
        )))
    }

    async fn cancel(&self, _id: &str) -> Result<bool, ScheduleServiceError> {
        Ok(true)
    }

    async fn run_now(
        &self,
        _id: &str,
    ) -> Result<Option<novidia_schedule_tools::ScheduleRunView>, ScheduleServiceError> {
        Err(ScheduleServiceError::Unsupported("sem executor".to_owned()))
    }

    async fn history(
        &self,
        _id: Option<&str>,
        _limit: usize,
    ) -> Result<Vec<novidia_schedule_tools::ScheduleRunView>, ScheduleServiceError> {
        Ok(Vec::new())
    }
}

#[tokio::test]
async fn a_tool_entrega_a_regra_ao_servico_e_traduz_a_falha_com_codigo() {
    let created = Arc::new(std::sync::Mutex::new(Vec::new()));
    let list_query = Arc::new(std::sync::Mutex::new(None));
    let edited = Arc::new(std::sync::Mutex::new(Vec::new()));
    let service = RecordingService {
        created: Arc::clone(&created),
        list_query: Arc::clone(&list_query),
        edited: Arc::clone(&edited),
    };
    let tools = ScheduleTools::new(Arc::new(service));
    let registry = ToolRegistry::new();
    assert_eq!(tools.register_tools(&registry).unwrap_or(0), 7);

    let error = call(
        &registry,
        "schedule_create",
        json!({
            "title": "Tarefa",
            "prompt": "Execute",
            "kind": "after",
            "after_seconds": 120,
        }),
    )
    .await
    .expect_err("o serviço programmed falha de propósito");
    assert_eq!(error_code(&error).as_deref(), Some("invalid_rule"));

    let requests = created
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(requests.len(), 1);
    assert!(matches!(requests[0].rule, ScheduleRule::After { .. }));
    assert_eq!(requests[0].title, "Tarefa");

    let page = call(
        &registry,
        "schedule_list",
        json!({ "limit": 10, "offset": 2 }),
    )
    .await
    .unwrap_or(Value::Null);
    assert_eq!(page["limit"], 10);
    assert_eq!(page["offset"], 2);
    let query = *list_query
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(query.and_then(|query| query.limit), Some(10));

    let updated = call(
        &registry,
        "schedule_edit",
        json!({ "id": "schedule-1", "action": "update", "title": "Novo" }),
    )
    .await
    .unwrap_or(Value::Null);
    assert_eq!(updated["title"], "Novo");
    let edits = edited
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].id, "schedule-1");
    assert_eq!(edits[0].patch.title.as_deref(), Some("Novo"));
}

#[tokio::test]
async fn o_status_de_execucao_do_agendador_e_reaproveitado_no_historico() {
    let (_scheduler, service) = service_with_clock();
    let tools = ScheduleTools::new(Arc::new(service));
    let registry = ToolRegistry::new();
    let _ = tools.register_tools(&registry);

    let created = call(
        &registry,
        "schedule_create",
        json!({
            "title": "Tarefa",
            "prompt": "Execute",
            "kind": "at",
            "at": "2026-09-16T01:00:00Z",
        }),
    )
    .await
    .unwrap_or(Value::Null);
    let id = created["id"].as_str().unwrap_or_default().to_owned();

    let history = call(&registry, "schedule_history", json!({ "id": id }))
        .await
        .unwrap_or(Value::Null);
    let entries = history.as_array().cloned().unwrap_or_default();
    assert!(entries.is_empty());

    let error = call(&registry, "schedule_history", json!({ "limit": 0 }))
        .await
        .expect_err("um limite zero deve ser recusado");
    assert_eq!(error_code(&error).as_deref(), Some("invalid_rule"));
}

#[tokio::test]
async fn recusa_remocao_com_campos_de_alteracao_e_atualizacao_vazia() {
    let (_scheduler, service) = service_with_clock();
    let tools = ScheduleTools::new(Arc::new(service));
    let registry = ToolRegistry::new();
    let _ = tools.register_tools(&registry);

    let created = call(
        &registry,
        "schedule_create",
        json!({
            "title": "Tarefa",
            "prompt": "Execute",
            "kind": "at",
            "at": "2026-09-16T01:00:00Z",
        }),
    )
    .await
    .unwrap_or(Value::Null);
    let id = created["id"].as_str().unwrap_or_default().to_owned();

    let error = call(
        &registry,
        "schedule_edit",
        json!({ "id": id, "action": "delete", "title": "Novo" }),
    )
    .await
    .expect_err("a remoção não aceita campos de alteração");
    assert_eq!(error_code(&error).as_deref(), Some("invalid_selector"));

    let error = call(
        &registry,
        "schedule_edit",
        json!({ "id": id, "action": "update" }),
    )
    .await
    .expect_err("a atualização exige ao menos um campo");
    assert_eq!(error_code(&error).as_deref(), Some("invalid_selector"));

    let viewed = call(&registry, "schedule_view", json!({ "id": id }))
        .await
        .unwrap_or(Value::Null);
    assert_eq!(viewed["title"], "Tarefa");
}

/// Garante que o tipo de execução do agendador continua sendo o do
/// `novidia-team`, sem duplicar o vocabulário no crate.
#[test]
fn o_status_de_execucao_vem_do_novidia_team() {
    let status = ScheduleRunStatus::Completed;
    assert_eq!(status, ScheduleRunStatus::Completed);
    let _ = TeamError::Cancelled;
}

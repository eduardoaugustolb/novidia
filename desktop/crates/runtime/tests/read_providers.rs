//! Testes dos providers reais expostos ao host pelo runtime.

use std::sync::Arc;

use chrono::{Duration, Utc};
use novidia_agent::{CancellationToken, ToolContext, ToolRegistry};
use novidia_deliverables::{DeliverablesRuntime, PresentedFile};
use novidia_host::{DeliverableProvider, ScheduleProvider};
use novidia_runtime::deliverables::RuntimeDeliverablesProvider;
use novidia_runtime::schedule::{RuntimeScheduleProvider, ScheduleRuntime};
use novidia_schedule_tools::CreateScheduleRequest;
use novidia_team::schedule::ScheduleRule;
use serde_json::json;

#[tokio::test]
async fn o_provider_de_agendamentos_projeta_a_tarefa_criada_na_sessao() {
    let schedule = ScheduleRuntime::new();
    let service = schedule.service_for_session("session-a");
    let created = service
        .create(CreateScheduleRequest {
            title: "Revisar o deploy".to_owned(),
            prompt: "Confira o deploy.".to_owned(),
            rule: ScheduleRule::After {
                delay: Duration::seconds(10).to_std().expect("duração válida"),
            },
        })
        .await
        .expect("a tarefa deve ser criada");

    let provider = RuntimeScheduleProvider::new(Arc::clone(&schedule));
    let items = provider.list().await.expect("a listagem deve funcionar");

    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item.id, created.id);
    assert_eq!(item.title, "Revisar o deploy");
    assert_eq!(item.prompt, "Confira o deploy.");
    assert_eq!(item.status, novidia_host::ScheduleStatus::Active);
    assert_eq!(item.rule.kind, novidia_host::ScheduleRuleKind::After);
    assert_eq!(item.rule.at, None);
    assert_eq!(item.rule.after_seconds, Some(10));
    assert_eq!(item.rule.every_seconds, None);
    assert_eq!(item.rule.expression, None);
    assert!(item.scheduled_at.is_some());
    assert!(item.created_at.is_some());
    assert_eq!(item.session_id.as_deref(), Some("session-a"));
}

#[tokio::test]
async fn o_provider_de_agendamentos_lista_a_tarefa_pausada() {
    let schedule = ScheduleRuntime::new();
    let service = schedule.service_for_session("session-a");
    let created = service
        .create(CreateScheduleRequest {
            title: "Tarefa pausada".to_owned(),
            prompt: "Não executar agora.".to_owned(),
            rule: ScheduleRule::At {
                at: Utc::now() + Duration::hours(1),
            },
        })
        .await
        .expect("a tarefa deve ser criada");
    service
        .edit(novidia_schedule_tools::EditScheduleRequest {
            id: created.id.clone(),
            patch: novidia_schedule_tools::SchedulePatch {
                active: Some(false),
                ..Default::default()
            },
        })
        .await
        .expect("a tarefa deve ser pausada");

    let provider = RuntimeScheduleProvider::new(Arc::clone(&schedule));
    let items = provider.list().await.expect("a listagem deve funcionar");

    assert_eq!(items.len(), 1);
    assert_eq!(items[0].status, novidia_host::ScheduleStatus::Paused);
}

#[tokio::test]
async fn o_provider_de_entregaveis_lista_o_registro_da_tool_present() {
    let root = tempfile::tempdir().expect("diretório temporário");
    let file = root.path().join("relatorio.md");
    std::fs::write(&file, "# Relatório\n").expect("arquivo escrito");

    let deliverables = Arc::new(DeliverablesRuntime::with_root(root.path().to_path_buf()));
    let registry = ToolRegistry::new();
    deliverables
        .register_tools(&registry)
        .expect("as tools de entregáveis devem ser registradas");

    let tool = registry
        .get("present")
        .expect("a tool present deve estar registrada");
    tool.execute(
        json!({ "files": [{ "path": file.to_string_lossy(), "description": "Relatório final" }] }),
        ToolContext::new("call-1", CancellationToken::new()),
    )
    .await
    .expect("a tool present deve executar");

    let provider = RuntimeDeliverablesProvider::new(Arc::clone(&deliverables));
    let items = provider.list().await.expect("a listagem deve funcionar");

    assert_eq!(items.len(), 1);
    assert_eq!(items[0].path, file.to_string_lossy());
    assert_eq!(items[0].description.as_deref(), Some("Relatório final"));
}

#[tokio::test]
async fn o_registro_de_entregaveis_vazio_produz_uma_lista_vazia() {
    let root = tempfile::tempdir().expect("diretório temporário");
    let deliverables = Arc::new(DeliverablesRuntime::with_root(root.path().to_path_buf()));
    deliverables
        .deliveries()
        .record(Vec::<PresentedFile>::new());

    let provider = RuntimeDeliverablesProvider::new(Arc::clone(&deliverables));
    let items = provider.list().await.expect("a listagem deve funcionar");

    assert!(items.is_empty());
}

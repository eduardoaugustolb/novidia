//! Testes de integração das rotas de agendamentos e entregáveis.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use novidia_host::{
    CREDENTIAL_HEADER, DeliverableItem, DeliverableProvider, Host, HostConfig, HostDependencies,
    HostError, ScheduleItem, ScheduleProvider, ScheduleRule, ScheduleRuleKind, ScheduleStatus,
};
use serde_json::{Value, json};

/// Provider de agendamentos com uma tarefa fixa.
struct FakeSchedules {
    schedules: Vec<ScheduleItem>,
}

#[async_trait]
impl ScheduleProvider for FakeSchedules {
    async fn list(&self) -> Result<Vec<ScheduleItem>, HostError> {
        Ok(self.schedules.clone())
    }
}

/// Provider de entregáveis com dois arquivos fixos.
struct FakeDeliverables {
    deliverables: Vec<DeliverableItem>,
}

#[async_trait]
impl DeliverableProvider for FakeDeliverables {
    async fn list(&self) -> Result<Vec<DeliverableItem>, HostError> {
        Ok(self.deliverables.clone())
    }
}

#[derive(Clone)]
struct TestHost {
    base_url: String,
    credential: String,
    client: reqwest::Client,
}

impl TestHost {
    async fn start(
        schedules: Option<Arc<dyn ScheduleProvider>>,
        deliverables: Option<Arc<dyn DeliverableProvider>>,
    ) -> TestHost {
        let workspace = temp_dir("workspace");
        let home = temp_dir("home");
        let config = HostConfig {
            workspace_root: workspace.clone(),
            home: home.clone(),
            ..HostConfig::default()
        };
        let mut dependencies = HostDependencies::in_memory();
        if let Some(provider) = schedules {
            dependencies.schedules = provider;
        }
        if let Some(provider) = deliverables {
            dependencies.deliverables = provider;
        }
        let host = Host::bind(config, dependencies)
            .await
            .expect("host faz bind");
        let base_url = host.base_url();
        let credential = host.credential().to_string();
        host.spawn();
        TestHost {
            base_url,
            credential,
            client: reqwest::Client::new(),
        }
    }

    async fn get_json(&self, path: &str) -> Value {
        let response = self
            .client
            .get(format!("{}{path}", self.base_url))
            .header(CREDENTIAL_HEADER, &self.credential)
            .send()
            .await
            .expect("requisição falhou");
        assert_eq!(response.status(), 200, "rota {path} falhou");
        response.json().await.expect("corpo inválido")
    }
}

fn temp_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("novidia-{prefix}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("diretório temporário");
    dir
}

fn fake_schedules() -> Arc<dyn ScheduleProvider> {
    Arc::new(FakeSchedules {
        schedules: vec![ScheduleItem {
            id: "schedule-1".to_owned(),
            title: "Revisar o deploy".to_owned(),
            prompt: "Confira o deploy.".to_owned(),
            status: ScheduleStatus::Active,
            rule: ScheduleRule {
                kind: ScheduleRuleKind::After,
                at: None,
                after_seconds: Some(10),
                every_seconds: None,
                expression: None,
            },
            scheduled_at: Some("2026-12-04T12:00:00Z".to_owned()),
            created_at: Some("2026-12-04T11:59:00Z".to_owned()),
            session_id: Some("session-1".to_owned()),
        }],
    })
}

fn fake_deliverables() -> Arc<dyn DeliverableProvider> {
    Arc::new(FakeDeliverables {
        deliverables: vec![
            DeliverableItem {
                path: "/workspace/relatorio.md".to_owned(),
                description: Some("Relatório final".to_owned()),
            },
            DeliverableItem {
                path: "/workspace/planilha.csv".to_owned(),
                description: None,
            },
        ],
    })
}

#[tokio::test]
async fn a_lista_de_agendamentos_traz_a_tarefa_com_o_contrato_exato() {
    let host = TestHost::start(Some(fake_schedules()), None).await;

    let body = host.get_json("/schedules").await;

    assert_eq!(
        body,
        json!({
            "schedules": [{
                "id": "schedule-1",
                "title": "Revisar o deploy",
                "prompt": "Confira o deploy.",
                "status": "active",
                "rule": {
                    "kind": "after",
                    "at": null,
                    "afterSeconds": 10,
                    "everySeconds": null,
                    "expression": null,
                },
                "scheduledAt": "2026-12-04T12:00:00Z",
                "createdAt": "2026-12-04T11:59:00Z",
                "sessionId": "session-1",
            }],
            "total": 1,
        })
    );
}

#[tokio::test]
async fn a_lista_de_entregaveis_traz_o_registro_com_o_contrato_exato() {
    let host = TestHost::start(None, Some(fake_deliverables())).await;

    let body = host.get_json("/deliverables").await;

    assert_eq!(
        body,
        json!({
            "deliverables": [
                {
                    "path": "/workspace/relatorio.md",
                    "description": "Relatório final",
                },
                {
                    "path": "/workspace/planilha.csv",
                    "description": null,
                },
            ],
        })
    );
}

#[tokio::test]
async fn as_listas_vazias_sao_serializadas() {
    let host = TestHost::start(None, None).await;

    assert_eq!(
        host.get_json("/schedules").await,
        json!({ "schedules": [], "total": 0 })
    );
    assert_eq!(
        host.get_json("/deliverables").await,
        json!({ "deliverables": [] })
    );
}

#[tokio::test]
async fn as_rotas_exigem_credencial() {
    let host = TestHost::start(None, None).await;

    for path in ["/schedules", "/deliverables"] {
        let response = host
            .client
            .get(format!("{}{path}", host.base_url))
            .send()
            .await
            .expect("requisição falhou");
        assert_eq!(response.status(), 401, "rota {path} não exigiu credencial");
    }
}

//! Testes de integração da rota de estado do planner (`GET /planner/state`).

use std::path::PathBuf;
use std::sync::Arc;

use novidia_host::{
    CREDENTIAL_HEADER, Host, HostCapabilities, HostConfig, HostDependencies, PlannerGoal,
    PlannerGoalMetric, PlannerPlan, PlannerPlanStep, PlannerPriority, PlannerProvider,
    PlannerStateResponse, PlannerStatus, PlannerTodo,
};
use serde_json::{Value, json};

#[derive(Clone)]
struct TestHost {
    base_url: String,
    credential: String,
    client: reqwest::Client,
}

impl TestHost {
    async fn start(capabilities: HostCapabilities) -> TestHost {
        let workspace = temp_dir("workspace");
        let home = temp_dir("home");
        let config = HostConfig {
            workspace_root: workspace.clone(),
            home: home.clone(),
            ..HostConfig::default()
        };
        let host =
            Host::bind_with_capabilities(config, HostDependencies::in_memory(), capabilities)
                .await
                .expect("host deveria fazer bind");
        let base_url = host.base_url();
        let credential = host.credential().to_string();
        host.spawn();
        TestHost {
            base_url,
            credential,
            client: reqwest::Client::new(),
        }
    }

    async fn start_default() -> TestHost {
        TestHost::start(HostCapabilities::default()).await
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
    let path = std::env::temp_dir().join(format!("novidia-host-{prefix}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&path).expect("diretório temporário");
    path
}

struct FakePlanner;

impl PlannerProvider for FakePlanner {
    fn state(&self) -> PlannerStateResponse {
        PlannerStateResponse {
            todos: vec![PlannerTodo {
                id: "todo-1".to_string(),
                title: "Escrever testes".to_string(),
                description: Some("Cobrir a rota do planner".to_string()),
                status: PlannerStatus::InProgress,
                priority: PlannerPriority::High,
                dependencies: vec!["todo-0".to_string()],
                tags: vec!["qualidade".to_string()],
                created_at: "2026-01-01T00:00:00Z".to_string(),
                updated_at: "2026-01-02T00:00:00Z".to_string(),
            }],
            plan: Some(PlannerPlan {
                id: "plan-1".to_string(),
                title: "Entregar o planner".to_string(),
                steps: vec![PlannerPlanStep {
                    id: "step-1".to_string(),
                    title: "Implementar a rota".to_string(),
                    status: PlannerStatus::Pending,
                    notes: vec!["aguardando revisão".to_string()],
                }],
                notes: vec!["nota do plano".to_string()],
                revisions: vec!["rev-1".to_string()],
                created_at: "2026-01-01T00:00:00Z".to_string(),
                updated_at: "2026-01-02T00:00:00Z".to_string(),
            }),
            goals: vec![PlannerGoal {
                id: "goal-1".to_string(),
                objective: "Publicar o estado do planner".to_string(),
                criteria: vec!["rota exposta".to_string()],
                metrics: vec![PlannerGoalMetric {
                    name: "cobertura".to_string(),
                    target: 1.0,
                    current: 0.5,
                    unit: Some("%".to_string()),
                }],
                status: "active".to_string(),
                progress: 0.5,
                deadline: None,
                parent_id: None,
                created_at: "2026-01-01T00:00:00Z".to_string(),
                updated_at: "2026-01-02T00:00:00Z".to_string(),
            }],
            current_goal_id: Some("goal-1".to_string()),
        }
    }
}

#[tokio::test]
async fn provider_default_retorna_estado_vazio() {
    let host = TestHost::start_default().await;

    let body = host.get_json("/planner/state").await;
    assert_eq!(
        body,
        json!({
            "todos": [],
            "plan": null,
            "goals": [],
            "currentGoalId": null,
        })
    );
}

#[tokio::test]
async fn provider_fake_sao_serializados_com_todos_os_campos() {
    let capabilities = HostCapabilities::default().with_planner(Arc::new(FakePlanner));
    let host = TestHost::start(capabilities).await;

    let body = host.get_json("/planner/state").await;
    assert_eq!(
        body,
        json!({
            "todos": [
                {
                    "id": "todo-1",
                    "title": "Escrever testes",
                    "description": "Cobrir a rota do planner",
                    "status": "in_progress",
                    "priority": "high",
                    "dependencies": ["todo-0"],
                    "tags": ["qualidade"],
                    "createdAt": "2026-01-01T00:00:00Z",
                    "updatedAt": "2026-01-02T00:00:00Z",
                }
            ],
            "plan": {
                "id": "plan-1",
                "title": "Entregar o planner",
                "steps": [
                    {
                        "id": "step-1",
                        "title": "Implementar a rota",
                        "status": "pending",
                        "notes": ["aguardando revisão"],
                    }
                ],
                "notes": ["nota do plano"],
                "revisions": ["rev-1"],
                "createdAt": "2026-01-01T00:00:00Z",
                "updatedAt": "2026-01-02T00:00:00Z",
            },
            "goals": [
                {
                    "id": "goal-1",
                    "objective": "Publicar o estado do planner",
                    "criteria": ["rota exposta"],
                    "metrics": [
                        {
                            "name": "cobertura",
                            "target": 1.0,
                            "current": 0.5,
                            "unit": "%",
                        }
                    ],
                    "status": "active",
                    "progress": 0.5,
                    "deadline": null,
                    "parentId": null,
                    "createdAt": "2026-01-01T00:00:00Z",
                    "updatedAt": "2026-01-02T00:00:00Z",
                }
            ],
            "currentGoalId": "goal-1",
        })
    );
}

#[tokio::test]
async fn rota_de_planner_exige_credencial() {
    let host = TestHost::start_default().await;

    let response = host
        .client
        .get(format!("{}/planner/state", host.base_url))
        .send()
        .await
        .expect("requisição sem credencial falhou");
    assert_eq!(response.status(), 401);
}

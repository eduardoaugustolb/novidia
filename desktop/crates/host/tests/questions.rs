//! Testes de integração das rotas de aprovações e perguntas do usuário.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use novidia_host::{
    AnswerQuestionRequest, CREDENTIAL_HEADER, Host, HostConfig, HostDependencies, HostError,
    PendingQuestion, QuestionProvider, QuestionSummary,
};
use serde_json::{Value, json};

struct FakeQuestions {
    pending: Vec<PendingQuestion>,
    answered: std::sync::Mutex<Vec<String>>,
}

#[async_trait]
impl QuestionProvider for FakeQuestions {
    async fn pending(&self) -> Vec<PendingQuestion> {
        self.pending.clone()
    }

    async fn answer(&self, id: &str, request: AnswerQuestionRequest) -> Result<(), HostError> {
        if request.answers.is_empty() {
            return Err(HostError::Invalid("resposta vazia".to_owned()));
        }
        self.answered
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(id.to_owned());
        Ok(())
    }
}

#[derive(Clone)]
struct TestHost {
    base_url: String,
    credential: String,
    client: reqwest::Client,
}

impl TestHost {
    async fn start(questions: Option<Arc<dyn QuestionProvider>>) -> TestHost {
        let workspace = temp_dir("workspace");
        let home = temp_dir("home");
        let config = HostConfig {
            workspace_root: workspace.clone(),
            home: home.clone(),
            ..HostConfig::default()
        };
        let mut dependencies = HostDependencies::in_memory();
        dependencies.questions = questions;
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

    async fn post_json(&self, path: &str, body: Value) -> (reqwest::StatusCode, Value) {
        let response = self
            .client
            .post(format!("{}{path}", self.base_url))
            .header(CREDENTIAL_HEADER, &self.credential)
            .json(&body)
            .send()
            .await
            .expect("requisição falhou");
        let status = response.status();
        let payload = response.json().await.unwrap_or(Value::Null);
        (status, payload)
    }
}

fn temp_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("novidia-{prefix}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("diretório temporário");
    dir
}

fn fake_questions() -> Arc<FakeQuestions> {
    Arc::new(FakeQuestions {
        pending: vec![PendingQuestion {
            id: "pergunta-1".to_owned(),
            session_id: "sessao-1".to_owned(),
            questions: vec![QuestionSummary {
                id: "q1".to_owned(),
                question: "Qual modelo devo usar?".to_owned(),
                header: Some("Modelo".to_owned()),
                options: vec!["rápido".to_owned(), "preciso".to_owned()],
                multi_select: false,
            }],
        }],
        answered: std::sync::Mutex::new(Vec::new()),
    })
}

#[tokio::test]
async fn a_lista_de_perguntas_traz_as_perguntas_pendentes() {
    let host = TestHost::start(Some(fake_questions())).await;

    let body = host.get_json("/questions").await;
    assert_eq!(
        body,
        json!({
            "questions": [{
                "id": "pergunta-1",
                "sessionId": "sessao-1",
                "questions": [{
                    "id": "q1",
                    "question": "Qual modelo devo usar?",
                    "header": "Modelo",
                    "options": ["rápido", "preciso"],
                    "multiSelect": false,
                }],
            }],
        })
    );
}

#[tokio::test]
async fn a_resposta_da_pergunta_e_aceita() {
    let host = TestHost::start(Some(fake_questions())).await;

    let (status, body) = host
        .post_json(
            "/questions/pergunta-1/answer",
            json!({ "answers": [{ "id": "q1", "selected": ["rápido"] }] }),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(body, json!({ "answered": true, "id": "pergunta-1" }));
}

#[tokio::test]
async fn uma_resposta_sem_respostas_e_recusada() {
    let host = TestHost::start(Some(fake_questions())).await;

    let (status, _) = host
        .post_json("/questions/pergunta-1/answer", json!({ "answers": [] }))
        .await;
    assert_eq!(status, 400);
}

#[tokio::test]
async fn a_resposta_sem_perguntas_publicadas_e_recusada() {
    let host = TestHost::start(None).await;

    let (status, _) = host
        .post_json(
            "/questions/pergunta-1/answer",
            json!({ "answers": [{ "id": "q1", "selected": ["rápido"] }] }),
        )
        .await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn a_lista_de_aprovações_vazia_e_serializada() {
    let host = TestHost::start(None).await;

    let body = host.get_json("/approvals").await;
    assert_eq!(body, json!({ "approvals": [] }));
}

#[tokio::test]
async fn as_rotas_exigem_credencial() {
    let host = TestHost::start(None).await;

    for path in ["/approvals", "/questions"] {
        let response = host
            .client
            .get(format!("{}{path}", host.base_url))
            .send()
            .await
            .expect("requisição falhou");
        assert_eq!(response.status(), 401, "rota {path} não exigeu credencial");
    }
}

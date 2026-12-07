use std::sync::{Arc, RwLock};
use std::time::Duration;

use novidia_host::CREDENTIAL_HEADER;
use serde_json::Value;

use super::models::{
    AccountAction, AnswerItem, Approvals, Benchmarks, Deliverables, Logs, McpServerCatalog,
    ModelCatalog, Orchestrator, PlannerState, Questions, Resources, Schedules, SkillCatalog, State,
    Telemetry, ToolCatalog,
};

#[derive(Clone)]
pub struct Client {
    endpoint: Arc<RwLock<(String, Option<String>)>>,
    http: reqwest::blocking::Client,
}

impl Client {
    pub fn new(base: impl Into<String>) -> Self {
        Self::with_token(base, None)
    }

    /// Cliente autenticado, usado nas rotas protegidas do host local.
    pub fn with_token(base: impl Into<String>, token: Option<String>) -> Self {
        let base = base.into();
        let http = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(5))
            .pool_max_idle_per_host(8)
            .pool_idle_timeout(Duration::from_secs(60))
            .tcp_nodelay(true)
            .build()
            .expect("falha ao criar o cliente HTTP");
        Self {
            endpoint: Arc::new(RwLock::new((base, token))),
            http,
        }
    }

    /// Cliente do host local do harness (URL e token do arquivo de endpoint).
    pub fn harness() -> Self {
        let endpoint = crate::host::discover_endpoint();
        Self::with_token(endpoint.base, endpoint.token)
    }

    pub fn base(&self) -> String {
        self.endpoint
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .0
            .clone()
    }

    pub fn update_endpoint(&self, base: impl Into<String>, token: Option<String>) {
        let mut guard = self
            .endpoint
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = (base.into(), token);
    }

    fn current_endpoint(&self) -> (String, Option<String>) {
        self.endpoint
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn state(&self) -> Result<State, String> {
        self.get("/dashboard/state")
    }

    pub fn telemetry(&self) -> Result<Telemetry, String> {
        self.get("/dashboard/telemetry")
    }

    pub fn resources(&self) -> Result<Resources, String> {
        self.get("/dashboard/resources")
    }

    pub fn logs(&self) -> Result<Logs, String> {
        self.get("/dashboard/logs")
    }

    pub fn models(&self) -> Result<ModelCatalog, String> {
        self.get("/v1/models")
    }

    pub fn orchestrator(&self) -> Result<Orchestrator, String> {
        self.get("/dashboard/orchestrator")
    }

    pub fn benchmarks(&self) -> Result<Benchmarks, String> {
        self.get("/dashboard/benchmarks")
    }

    /// Skills habilitadas no harness (`GET /skills`).
    pub fn skills(&self) -> Result<SkillCatalog, String> {
        self.get("/skills")
    }

    /// Servidores MCP registrados (`GET /mcp/servers`).
    pub fn mcp_servers(&self) -> Result<McpServerCatalog, String> {
        self.get("/mcp/servers")
    }

    /// Catálogo de tools do harness (`GET /tools`).
    pub fn tools(&self) -> Result<ToolCatalog, String> {
        self.get("/tools")
    }

    /// Estado do planner do harness (`GET /planner/state`).
    pub fn planner_state(&self) -> Result<PlannerState, String> {
        self.get("/planner/state")
    }

    /// Aprovações de tools pendentes (`GET /approvals`).
    pub fn approvals(&self) -> Result<Approvals, String> {
        self.get("/approvals")
    }

    /// Perguntas do agente aguardando resposta (`GET /questions`).
    pub fn questions(&self) -> Result<Questions, String> {
        self.get("/questions")
    }

    /// Tarefas agendadas pelo harness (`GET /schedules`).
    pub fn schedules(&self) -> Result<Schedules, String> {
        self.get("/schedules")
    }

    /// Arquivos entregues ao usuário (`GET /deliverables`).
    pub fn deliverables(&self) -> Result<Deliverables, String> {
        self.get("/deliverables")
    }

    /// Aprova ou recusa uma tool (`POST /approvals/:id`).
    pub fn approve(&self, id: &str, approved: bool) -> Result<Value, String> {
        self.post_authorized(
            &format!("/approvals/{}", id),
            &serde_json::json!({ "approved": approved }),
        )
    }

    /// Responde às perguntas de um conjunto (`POST /questions/:id/answer`).
    pub fn answer_question(&self, id: &str, answers: &[AnswerItem]) -> Result<Value, String> {
        self.post_authorized(
            &format!("/questions/{}/answer", id),
            &serde_json::json!({ "answers": answers }),
        )
    }

    pub fn account_action(&self, action: &AccountAction) -> Result<Value, String> {
        self.post(
            "/dashboard/accounts",
            &serde_json::to_value(action).map_err(|error| error.to_string())?,
        )
    }

    pub fn save_settings(&self, changes: &Value) -> Result<Value, String> {
        self.post("/dashboard/settings", changes)
    }

    pub fn restart(&self, scope: &str, wait: bool) -> Result<Value, String> {
        self.post(
            "/dashboard/restart",
            &serde_json::json!({ "scope": scope, "wait": wait }),
        )
    }

    pub fn reset_peaks(&self) -> Result<Resources, String> {
        self.post(
            "/dashboard/resources",
            &serde_json::json!({ "action": "reset_peaks" }),
        )
    }

    fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, String> {
        let (base, token) = self.current_endpoint();
        let url = format!("{}{}", base.trim_end_matches('/'), path);
        let mut request = self.http.get(&url);
        if let Some(token) = &token {
            request = request
                .header(CREDENTIAL_HEADER, token)
                .header("authorization", format!("Bearer {}", token));
        }
        let response = request.send().map_err(|error| error.to_string())?;
        if !response.status().is_success() {
            return Err(format!("HTTP {} em {}", response.status(), url));
        }
        response.json().map_err(|error| error.to_string())
    }

    fn post<T: serde::de::DeserializeOwned>(&self, path: &str, body: &Value) -> Result<T, String> {
        let (base, _) = self.current_endpoint();
        let origin = base.trim_end_matches('/');
        let url = format!("{}{}", origin, path);
        let response = self
            .http
            .post(&url)
            // O proxy aceita escrita apenas de cliente local: o Origin precisa
            // ser exatamente a origem pública e o content-type não leva charset.
            .header("origin", origin)
            .header("content-type", "application/json")
            .body(serde_json::to_vec(body).map_err(|error| error.to_string())?)
            .send()
            .map_err(|error| error.to_string())?;
        let status = response.status();
        let payload = response.json::<Value>().unwrap_or(Value::Null);
        if !status.is_success() {
            let message = payload
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(|message| message.as_str())
                .unwrap_or("falha na operação");
            return Err(message.to_string());
        }
        serde_json::from_value(payload).map_err(|error| error.to_string())
    }

    /// POST autenticado do host local (Bearer + JSON, sem checagem de origem).
    fn post_authorized<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        body: &Value,
    ) -> Result<T, String> {
        let (base, token) = self.current_endpoint();
        let url = format!("{}{}", base.trim_end_matches('/'), path);
        let mut request = self
            .http
            .post(&url)
            .header("content-type", "application/json");
        if let Some(token) = &token {
            request = request
                .header(CREDENTIAL_HEADER, token)
                .header("authorization", format!("Bearer {}", token));
        }
        let response = request
            .body(serde_json::to_vec(body).map_err(|error| error.to_string())?)
            .send()
            .map_err(|error| error.to_string())?;
        let status = response.status();
        let payload = response.json::<Value>().unwrap_or(Value::Null);
        if !status.is_success() {
            let message = payload
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(|message| message.as_str())
                .unwrap_or("falha na operação");
            return Err(message.to_string());
        }
        serde_json::from_value(payload).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    /// Servidor de teste que responde a uma única requisição HTTP.
    ///
    /// Devolve a requisição completa (cabeçalhos e corpo) para inspeção.
    fn stub_server(response_body: &'static str) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind do stub");
        let address = listener.local_addr().expect("endereço do stub");
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("conexão do stub");
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            let header_end = loop {
                let read = stream.read(&mut buffer).expect("leitura do stub");
                if read == 0 {
                    break None;
                }
                request.extend_from_slice(&buffer[..read]);
                if let Some(index) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                    break Some(index + 4);
                }
            };
            let Some(header_end) = header_end else {
                return String::from_utf8_lossy(&request).to_string();
            };
            let headers = String::from_utf8_lossy(&request[..header_end]).to_lowercase();
            let length = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            while request.len() < header_end + length {
                let read = stream.read(&mut buffer).expect("leitura do corpo");
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            );
            stream
                .write_all(response.as_bytes())
                .expect("escrita do stub");
            stream.flush().expect("flush do stub");
            String::from_utf8_lossy(&request).to_string()
        });
        (format!("http://{}", address), handle)
    }

    #[test]
    fn skills_request_uses_the_path_and_the_bearer_token() {
        let (base, server) = stub_server(
            r#"{"skills":[{"name":"pdf","description":"Extrai texto","source":"builtin","enabled":true,"path":"/skills/pdf"}]}"#,
        );
        let client = Client::with_token(base, Some("segredo".to_string()));

        let catalog = client.skills().expect("catálogo de skills");

        assert_eq!(catalog.skills.len(), 1);
        assert_eq!(catalog.skills[0].name, "pdf");
        let request = server.join().expect("thread do stub");
        assert!(
            request.starts_with("GET /skills "),
            "requisição: {}",
            request
        );
        assert!(
            request
                .to_lowercase()
                .contains("authorization: bearer segredo"),
            "requisição: {}",
            request
        );
    }

    #[test]
    fn http_errors_are_reported_as_errors() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind do stub");
        let address = listener.local_addr().expect("endereço do stub");
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("conexão do stub");
            let mut buffer = [0_u8; 1024];
            let _ = stream.read(&mut buffer);
            let body = "{}";
            let response = format!(
                "HTTP/1.1 503 Service Unavailable\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream
                .write_all(response.as_bytes())
                .expect("escrita do stub");
        });

        let client = Client::new(format!("http://{}", address));
        let error = client.tools().expect_err("a requisição deve falhar");
        assert!(error.contains("503"), "erro: {}", error);
    }

    #[test]
    fn planner_state_uses_the_host_path_and_the_bearer_token() {
        let (base, server) = stub_server(
            r#"{"todos":[],"plan":{"id":"p1","title":"Plano","steps":[],"notes":[],"revisions":[]},"goals":[],"currentGoalId":null}"#,
        );
        let client = Client::with_token(base, Some("segredo".to_string()));

        let state = client.planner_state().expect("estado do planner");

        assert!(state.todos.is_empty());
        assert_eq!(state.plan.title, "Plano");
        assert!(state.current_goal_id.is_none());
        let request = server.join().expect("thread do stub");
        assert!(
            request.starts_with("GET /planner/state "),
            "requisição: {}",
            request
        );
        assert!(
            request
                .to_lowercase()
                .contains("authorization: bearer segredo"),
            "requisição: {}",
            request
        );
    }

    #[test]
    fn approvals_request_uses_the_path_and_the_bearer_token() {
        let (base, server) =
            stub_server(r#"{"approvals":[{"id":"ap1","tool":"shell","sessionId":"s1"}]}"#);
        let client = Client::with_token(base, Some("segredo".to_string()));

        let catalog = client.approvals().expect("catálogo de aprovações");

        assert_eq!(catalog.approvals.len(), 1);
        assert_eq!(catalog.approvals[0].tool, "shell");
        let request = server.join().expect("thread do stub");
        assert!(
            request.starts_with("GET /approvals "),
            "requisição: {}",
            request
        );
        assert!(
            request
                .to_lowercase()
                .contains("authorization: bearer segredo"),
            "requisição: {}",
            request
        );
    }

    #[test]
    fn questions_request_uses_the_path_and_the_bearer_token() {
        let (base, server) = stub_server(
            r#"{"questions":[{"id":"q1","sessionId":"s1","questions":[{"id":"q1a","question":"Seguir?","header":"Continuar","options":["Sim","Não"],"multiSelect":true}]}]}"#,
        );
        let client = Client::with_token(base, Some("segredo".to_string()));

        let catalog = client.questions().expect("catálogo de perguntas");

        assert_eq!(catalog.questions.len(), 1);
        assert_eq!(catalog.questions[0].questions[0].options.len(), 2);
        let request = server.join().expect("thread do stub");
        assert!(
            request.starts_with("GET /questions "),
            "requisição: {}",
            request
        );
        assert!(
            request
                .to_lowercase()
                .contains("authorization: bearer segredo"),
            "requisição: {}",
            request
        );
    }

    #[test]
    fn schedules_request_uses_the_path_and_the_bearer_token() {
        let (base, server) = stub_server(
            r#"{"schedules":[{"id":"s1","title":"Tarefa","prompt":"resumo","status":"active","rule":{"kind":"after","at":null,"afterSeconds":10,"everySeconds":null,"expression":null},"scheduledAt":"2026-12-04T12:00:00Z","createdAt":null,"sessionId":"sess"}],"total":1}"#,
        );
        let client = Client::with_token(base, Some("segredo".to_string()));

        let catalog = client.schedules().expect("catálogo de agendamentos");

        assert_eq!(catalog.schedules.len(), 1);
        assert_eq!(catalog.total, Some(1));
        assert_eq!(catalog.schedules[0].rule.after_seconds, Some(10));
        let request = server.join().expect("thread do stub");
        assert!(
            request.starts_with("GET /schedules "),
            "requisição: {}",
            request
        );
        assert!(
            request
                .to_lowercase()
                .contains("authorization: bearer segredo"),
            "requisição: {}",
            request
        );
    }

    #[test]
    fn deliverables_request_uses_the_path_and_the_bearer_token() {
        let (base, server) = stub_server(
            r#"{"deliverables":[{"path":"/tmp/relatorio.pdf","description":"Relatório final"}]}"#,
        );
        let client = Client::with_token(base, Some("segredo".to_string()));

        let catalog = client.deliverables().expect("catálogo de entregáveis");

        assert_eq!(catalog.deliverables.len(), 1);
        assert_eq!(catalog.deliverables[0].path, "/tmp/relatorio.pdf");
        let request = server.join().expect("thread do stub");
        assert!(
            request.starts_with("GET /deliverables "),
            "requisição: {}",
            request
        );
        assert!(
            request
                .to_lowercase()
                .contains("authorization: bearer segredo"),
            "requisição: {}",
            request
        );
    }

    #[test]
    fn approval_action_posts_the_path_and_the_decision() {
        let (base, server) = stub_server("{}");
        let client = Client::with_token(base, Some("segredo".to_string()));

        client.approve("ap1", false).expect("aprovação registrada");

        let request = server.join().expect("thread do stub");
        assert!(
            request.starts_with("POST /approvals/ap1 "),
            "requisição: {}",
            request
        );
        assert!(
            request
                .to_lowercase()
                .contains("authorization: bearer segredo"),
            "requisição: {}",
            request
        );
        assert!(
            request.contains(r#"{"approved":false}"#),
            "requisição: {}",
            request
        );
    }

    #[test]
    fn answer_action_posts_the_path_and_the_answers() {
        let (base, server) = stub_server("{}");
        let client = Client::with_token(base, Some("segredo".to_string()));
        let answers = vec![AnswerItem {
            id: "q1a".to_string(),
            selected: vec!["Sim".to_string()],
            custom: Some("depois".to_string()),
        }];

        client
            .answer_question("q1", &answers)
            .expect("resposta registrada");

        let request = server.join().expect("thread do stub");
        assert!(
            request.starts_with("POST /questions/q1/answer "),
            "requisição: {}",
            request
        );
        assert!(
            request
                .to_lowercase()
                .contains("authorization: bearer segredo"),
            "requisição: {}",
            request
        );
        assert!(
            request.contains(r#""id":"q1a""#) && request.contains(r#""selected":["Sim"]"#),
            "requisição: {}",
            request
        );
    }
}

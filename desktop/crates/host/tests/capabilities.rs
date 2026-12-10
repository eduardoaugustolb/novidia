//! Testes de integração das rotas de capacidades (`/skills`, `/mcp/servers`
//! e `/tools`).

use std::path::PathBuf;
use std::sync::Arc;

use novidia_host::{
    CREDENTIAL_HEADER, Host, HostCapabilities, HostConfig, HostDependencies, McpProvider,
    McpServerInfo, McpStatus, McpTransport, SkillInfo, SkillProvider, ToolCatalogProvider,
    ToolInfo,
};
use serde_json::Value;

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

struct FakeSkills;

impl SkillProvider for FakeSkills {
    fn skills(&self) -> Vec<SkillInfo> {
        vec![SkillInfo {
            name: "pdf".to_string(),
            description: "Extrai texto de PDFs".to_string(),
            source: "builtin".to_string(),
            enabled: true,
            user_invocable: true,
            path: "/skills/pdf".to_string(),
        }]
    }
}

struct FakeMcp;

impl McpProvider for FakeMcp {
    fn mcp_servers(&self) -> Vec<McpServerInfo> {
        vec![McpServerInfo {
            name: "filesystem".to_string(),
            transport: McpTransport::Stdio,
            command: "npx mcp-server-filesystem".to_string(),
            url: String::new(),
            status: McpStatus::Connected,
            tools: vec!["read_file".to_string(), "write_file".to_string()],
        }]
    }
}

struct FakeTools;

impl ToolCatalogProvider for FakeTools {
    fn tools(&self) -> Vec<ToolInfo> {
        vec![ToolInfo {
            name: "read_file".to_string(),
            description: "Lê um arquivo do workspace".to_string(),
            source: "mcp:filesystem".to_string(),
        }]
    }
}

#[tokio::test]
async fn providers_default_retornam_listas_vazias() {
    let host = TestHost::start_default().await;

    let body = host.get_json("/skills").await;
    assert_eq!(body["skills"].as_array().map(Vec::len), Some(0), "{body}");

    let body = host.get_json("/mcp/servers").await;
    assert_eq!(body["servers"].as_array().map(Vec::len), Some(0), "{body}");

    let body = host.get_json("/tools").await;
    assert_eq!(body["tools"].as_array().map(Vec::len), Some(0), "{body}");
}

#[tokio::test]
async fn providers_fake_sao_serializados() {
    let capabilities =
        HostCapabilities::new(Arc::new(FakeSkills), Arc::new(FakeMcp), Arc::new(FakeTools));
    let host = TestHost::start(capabilities).await;

    let body = host.get_json("/skills").await;
    let skills = body["skills"].as_array().expect("lista de skills");
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0]["name"], "pdf");
    assert_eq!(skills[0]["description"], "Extrai texto de PDFs");
    assert_eq!(skills[0]["source"], "builtin");
    assert_eq!(skills[0]["enabled"], true);
    assert_eq!(skills[0]["user_invocable"], true);
    assert_eq!(skills[0]["path"], "/skills/pdf");

    let body = host.get_json("/mcp/servers").await;
    let servers = body["servers"].as_array().expect("lista de servidores");
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0]["name"], "filesystem");
    assert_eq!(servers[0]["transport"], "stdio");
    assert_eq!(servers[0]["command"], "npx mcp-server-filesystem");
    assert_eq!(servers[0]["url"], "");
    assert_eq!(servers[0]["status"], "connected");
    assert_eq!(
        servers[0]["tools"].as_array().map(Vec::len),
        Some(2),
        "{body}"
    );
    assert_eq!(servers[0]["tools"][0], "read_file");

    let body = host.get_json("/tools").await;
    let tools = body["tools"].as_array().expect("lista de ferramentas");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "read_file");
    assert_eq!(tools[0]["description"], "Lê um arquivo do workspace");
    assert_eq!(tools[0]["source"], "mcp:filesystem");
}

#[tokio::test]
async fn setters_trocam_os_providers_em_tempo_de_execucao() {
    let workspace = temp_dir("workspace");
    let home = temp_dir("home");
    let config = HostConfig {
        workspace_root: workspace.clone(),
        home: home.clone(),
        ..HostConfig::default()
    };
    let host = Host::bind(config, HostDependencies::in_memory())
        .await
        .expect("host deveria fazer bind");
    let base_url = host.base_url();
    let credential = host.credential().to_string();
    host.set_capabilities(HostCapabilities::new(
        Arc::new(FakeSkills),
        Arc::new(FakeMcp),
        Arc::new(FakeTools),
    ));
    host.spawn();

    let client = reqwest::Client::new();
    let response = client
        .get(format!("{base_url}/skills"))
        .header(CREDENTIAL_HEADER, &credential)
        .send()
        .await
        .expect("requisição falhou");
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("corpo inválido");
    assert_eq!(body["skills"][0]["name"], "pdf");

    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn rotas_de_capacidades_exigem_credencial() {
    let host = TestHost::start_default().await;
    for path in ["/skills", "/mcp/servers", "/tools"] {
        let response = host
            .client
            .get(format!("{}{path}", host.base_url))
            .send()
            .await
            .expect("requisição sem credencial falhou");
        assert_eq!(response.status(), 401, "rota {path} não exigiu credencial");
    }
}

#[test]
fn default_das_capabilities_usa_providers_vazios() {
    let capabilities = HostCapabilities::default();
    assert!(capabilities.skills().is_empty());
    assert!(capabilities.mcp_servers().is_empty());
    assert!(capabilities.tools().is_empty());
}

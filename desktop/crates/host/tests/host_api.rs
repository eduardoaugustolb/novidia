//! Testes de integração das rotas de workspace, terminal e settings.

use std::path::{Path, PathBuf};
use std::time::Duration;

use novidia_host::{CREDENTIAL_HEADER, Host, HostConfig, HostDependencies};
use serde_json::Value;

#[derive(Clone)]
struct TestHost {
    base_url: String,
    credential: String,
    client: reqwest::Client,
}

impl TestHost {
    async fn start(workspace: &Path, home: &Path) -> TestHost {
        let config = HostConfig {
            workspace_root: workspace.to_path_buf(),
            home: home.to_path_buf(),
            ..HostConfig::default()
        };
        let host = Host::bind(config, HostDependencies::in_memory())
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

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.base_url))
            .header(CREDENTIAL_HEADER, &self.credential)
    }
}

fn temp_dir(prefix: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("novidia-host-{prefix}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&path).expect("diretório temporário");
    path
}

#[tokio::test]
async fn lista_e_le_arquivos_do_workspace() {
    let workspace = temp_dir("workspace");
    let home = temp_dir("home");
    std::fs::create_dir_all(workspace.join("src")).expect("subdiretório");
    std::fs::write(workspace.join("notes.txt"), "primeira linha\n").expect("arquivo");
    std::fs::write(workspace.join("src/main.rs"), "fn main() {}\n").expect("arquivo");
    let host = TestHost::start(&workspace, &home).await;

    let response = host
        .request(reqwest::Method::GET, "/workspace/files?path=")
        .send()
        .await
        .expect("listagem falhou");
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("corpo inválido");
    let entries = body["entries"].as_array().expect("lista de entradas");
    assert_eq!(entries.len(), 2);
    let names: Vec<&str> = entries
        .iter()
        .map(|entry| entry["name"].as_str().unwrap_or_default())
        .collect();
    assert!(names.contains(&"notes.txt"), "{names:?}");
    assert!(names.contains(&"src"), "{names:?}");
    let notes = entries
        .iter()
        .find(|entry| entry["name"] == "notes.txt")
        .expect("entrada notes.txt");
    assert_eq!(notes["kind"], "file");
    assert_eq!(notes["path"], "notes.txt");
    assert_eq!(notes["size"], 15);
    assert!(notes["modified_ms"].as_u64().unwrap_or_default() > 0);

    let response = host
        .request(reqwest::Method::GET, "/workspace/file?path=notes.txt")
        .send()
        .await
        .expect("leitura falhou");
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("corpo inválido");
    assert_eq!(body["content"], "primeira linha\n");
    assert_eq!(body["encoding"], "utf8");
    assert_eq!(body["truncated"], false);
    assert_eq!(body["size"], 15);

    let response = host
        .request(reqwest::Method::GET, "/workspace/search?q=main&path=")
        .send()
        .await
        .expect("busca falhou");
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("corpo inválido");
    let matches = body["matches"].as_array().expect("lista de matches");
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0]["path"], "src/main.rs");
    assert_eq!(matches[0]["line"], 1);
    assert_eq!(matches[0]["column"], 4);

    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn rejeita_path_traversal() {
    let workspace = temp_dir("workspace");
    let home = temp_dir("home");
    std::fs::write(workspace.join("notes.txt"), "conteúdo").expect("arquivo");
    let outside = temp_dir("outside");
    std::fs::write(outside.join("secret.txt"), "segredo").expect("arquivo");
    let host = TestHost::start(&workspace, &home).await;

    for path in [
        "/workspace/file?path=../secret.txt",
        "/workspace/file?path=..%2Fsecret.txt",
        "/workspace/files?path=../",
        "/workspace/search?q=segredo&path=../",
    ] {
        let response = host
            .request(reqwest::Method::GET, path)
            .send()
            .await
            .expect("requisição falhou");
        assert_eq!(
            response.status(),
            400,
            "rota {path} não rejeitou o traversal"
        );
        let body: Value = response.json().await.expect("corpo inválido");
        assert!(
            body["error"]
                .as_str()
                .unwrap_or_default()
                .contains("traversal"),
            "erro inesperado: {body}"
        );
    }

    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&outside);
}

#[tokio::test]
async fn cria_terminal_e_lê_a_saida() {
    if !Path::new("/bin/sh").exists() {
        eprintln!("skipping: no shell available");
        return;
    }
    let workspace = temp_dir("workspace");
    let home = temp_dir("home");
    let host = TestHost::start(&workspace, &home).await;

    let response = host
        .request(reqwest::Method::POST, "/terminals")
        .json(&serde_json::json!({
            "command": "/bin/sh",
            "args": ["-c", "read line; echo got:$line"],
            "cols": 80,
            "rows": 24
        }))
        .send()
        .await
        .expect("criação do terminal falhou");
    assert_eq!(response.status(), 201);
    let body: Value = response.json().await.expect("corpo inválido");
    let id = body["id"].as_str().expect("terminal sem id").to_string();
    assert!(body["backend"].as_str().is_some(), "{body}");

    let response = host
        .request(reqwest::Method::GET, "/terminals")
        .send()
        .await
        .expect("listagem falhou");
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("corpo inválido");
    let terminals = body.as_array().expect("lista de terminais");
    assert_eq!(terminals.len(), 1);
    assert_eq!(terminals[0]["id"], id.as_str());
    assert_eq!(terminals[0]["status"], "running");

    let response = host
        .request(reqwest::Method::POST, &format!("/terminals/{id}/input"))
        .json(&serde_json::json!({ "data": "value\n" }))
        .send()
        .await
        .expect("envio de entrada falhou");
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("corpo inválido");
    assert_eq!(body["ok"], true);

    let output = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let response = host
                .request(reqwest::Method::GET, &format!("/terminals/{id}/output"))
                .send()
                .await
                .expect("leitura da saída falhou");
            assert_eq!(response.status(), 200);
            let body: Value = response.json().await.expect("corpo inválido");
            let text: String = body["chunks"]
                .as_array()
                .expect("chunks")
                .iter()
                .filter_map(|chunk| chunk["text"].as_str().map(str::to_string))
                .collect();
            if text.contains("got:value") {
                return body;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("timeout esperando a saída do terminal");
    assert!(output["seq"].as_u64().unwrap_or_default() >= 1);

    let response = host
        .request(reqwest::Method::POST, &format!("/terminals/{id}/resize"))
        .json(&serde_json::json!({ "cols": 100, "rows": 30 }))
        .send()
        .await
        .expect("resize falhou");
    assert_eq!(response.status(), 200);

    let response = host
        .request(reqwest::Method::POST, &format!("/terminals/{id}/kill"))
        .send()
        .await
        .expect("kill falhou");
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("corpo inválido");
    assert_eq!(body["ok"], true);

    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn settings_faz_round_trip() {
    let workspace = temp_dir("workspace");
    let home = temp_dir("home");
    let host = TestHost::start(&workspace, &home).await;

    let response = host
        .request(reqwest::Method::GET, "/settings")
        .send()
        .await
        .expect("leitura das settings falhou");
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("corpo inválido");
    assert_eq!(body["provider"], "deepseek");
    assert_eq!(body["sandbox"], "workspace-write");

    let response = host
        .request(reqwest::Method::POST, "/settings")
        .json(&serde_json::json!({
            "changes": {
                "model": "deepseek-v4-flash",
                "temperature": 0.7,
                "telemetry": true
            }
        }))
        .send()
        .await
        .expect("escrita das settings falhou");
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("corpo inválido");
    assert_eq!(body["model"], "deepseek-v4-flash");
    assert_eq!(body["temperature"], 0.7);
    assert_eq!(body["telemetry"], true);

    let response = host
        .request(reqwest::Method::GET, "/settings")
        .send()
        .await
        .expect("leitura das settings falhou");
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("corpo inválido");
    assert_eq!(body["model"], "deepseek-v4-flash");
    assert_eq!(body["temperature"], 0.7);
    assert_eq!(body["telemetry"], true);
    assert_eq!(body["provider"], "deepseek");

    assert!(
        home.join("settings.json").exists(),
        "settings.json não foi gravado"
    );

    let response = host
        .request(reqwest::Method::POST, "/settings")
        .json(&serde_json::json!({ "changes": { "temperature": 9.0 } }))
        .send()
        .await
        .expect("escrita inválida deveria falhar");
    assert_eq!(response.status(), 400);

    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_dir_all(&home);
}

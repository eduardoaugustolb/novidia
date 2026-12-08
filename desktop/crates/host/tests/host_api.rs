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

#[tokio::test]
async fn approval_mode_global_events_session_patch_delete_btw_diffs_e_terminal_owner() {
    use futures::StreamExt;

    let workspace = temp_dir("workspace");
    let home = temp_dir("home");
    let host = TestHost::start(&workspace, &home).await;

    // 1. GET /approval-mode defaults to normal; POST /approval-mode updates dynamically.
    let mode_resp = host
        .request(reqwest::Method::GET, "/approval-mode")
        .send()
        .await
        .expect("get approval-mode");
    assert_eq!(mode_resp.status(), 200);
    let body: Value = mode_resp.json().await.expect("json");
    assert_eq!(body["mode"], "normal");

    let sse_task = tokio::spawn({
        let host = host.clone();
        async move {
            let response = host
                .request(reqwest::Method::GET, "/events")
                .send()
                .await
                .expect("open global /events");
            assert_eq!(response.status(), 200);
            let mut stream = response.bytes_stream();
            let mut buffer = String::new();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while tokio::time::Instant::now() < deadline {
                if let Ok(Some(Ok(chunk))) =
                    tokio::time::timeout(Duration::from_secs(5), stream.next()).await
                {
                    buffer.push_str(&String::from_utf8_lossy(&chunk));
                    if buffer.contains("approval.mode_changed")
                        && buffer.contains("session.deleted")
                        && buffer.contains("terminal.exited")
                    {
                        return buffer;
                    }
                } else {
                    break;
                }
            }
            buffer
        }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;

    let set_mode = host
        .request(reqwest::Method::POST, "/approval-mode")
        .json(&serde_json::json!({ "mode": "accept_edits" }))
        .send()
        .await
        .expect("post approval-mode");
    assert_eq!(set_mode.status(), 200);
    let set_body: Value = set_mode.json().await.expect("json");
    assert_eq!(set_body["mode"], "accept_edits");

    // 2. Create session with workspace, PATCH (title/workspace/pinned/archived), diffs, btw, DELETE.
    let created = host
        .request(reqwest::Method::POST, "/sessions")
        .json(&serde_json::json!({
            "title": "Inicial",
            "workspace": workspace.to_string_lossy(),
        }))
        .send()
        .await
        .expect("create session");
    assert_eq!(created.status(), 201);
    let detail: Value = created.json().await.expect("json");
    let sid = detail["id"].as_str().expect("session id").to_owned();
    assert_eq!(detail["workspace"], workspace.to_string_lossy().as_ref());

    let patched = host
        .request(reqwest::Method::PATCH, &format!("/sessions/{sid}"))
        .json(&serde_json::json!({
            "title": "Atualizada",
            "pinned": true,
            "archived": true,
        }))
        .send()
        .await
        .expect("patch session");
    assert_eq!(patched.status(), 200);
    let patched_body: Value = patched.json().await.expect("json");
    assert_eq!(patched_body["title"], "Atualizada");
    assert_eq!(patched_body["pinned"], true);
    assert_eq!(patched_body["archived"], true);

    let diffs = host
        .request(reqwest::Method::GET, &format!("/sessions/{sid}/diffs"))
        .send()
        .await
        .expect("get diffs");
    assert_eq!(diffs.status(), 200);
    let diffs_body: Value = diffs.json().await.expect("json");
    assert_eq!(diffs_body["sessionId"], sid);
    assert_eq!(diffs_body["totalAdded"], 0);

    let btw = host
        .request(reqwest::Method::POST, &format!("/sessions/{sid}/btw"))
        .json(&serde_json::json!({ "question": "o que falta?" }))
        .send()
        .await
        .expect("post btw");
    assert_eq!(btw.status(), 200);
    let btw_body: Value = btw.json().await.expect("json");
    assert!(btw_body["answer"].as_str().unwrap_or_default().contains("o que falta?"));

    // 3. Spawn an Agent-owned terminal and verify owner tag in /terminals and global /events.
    if Path::new("/bin/sh").exists() {
        let term = host
            .request(reqwest::Method::POST, "/terminals")
            .json(&serde_json::json!({
                "command": "/bin/sh",
                "args": ["-c", "echo agent-run"],
                "owner": "agent"
            }))
            .send()
            .await
            .expect("create agent terminal");
        assert_eq!(term.status(), 201);
        let term_body: Value = term.json().await.expect("json");
        assert_eq!(term_body["owner"], "agent");
    }

    let deleted = host
        .request(reqwest::Method::DELETE, &format!("/sessions/{sid}"))
        .send()
        .await
        .expect("delete session");
    assert_eq!(deleted.status(), 200);

    let sse_dump = sse_task.await.expect("sse task");
    assert!(sse_dump.contains("event: approval.mode_changed"), "{sse_dump}");
    assert!(sse_dump.contains("event: session.created"), "{sse_dump}");
    assert!(sse_dump.contains("event: session.updated"), "{sse_dump}");
    assert!(sse_dump.contains("event: session.deleted"), "{sse_dump}");
    if Path::new("/bin/sh").exists() {
        assert!(sse_dump.contains("event: terminal.exited"), "{sse_dump}");
        assert!(sse_dump.contains("\"owner\":\"agent\""), "{sse_dump}");
    }

    // 4. Last-Event-ID replay on /events skips earlier events.
    let replay = host
        .request(reqwest::Method::GET, "/events?lastEventId=1")
        .send()
        .await
        .expect("replay /events");
    assert_eq!(replay.status(), 200);
    let mut replay_stream = replay.bytes_stream();
    let chunk = tokio::time::timeout(Duration::from_secs(2), replay_stream.next())
        .await
        .expect("timeout replay")
        .expect("stream")
        .expect("bytes");
    let text = String::from_utf8_lossy(&chunk);
    assert!(!text.contains("\nid: 1\n"), "should skip event 1: {text}");

    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_dir_all(&home);
}

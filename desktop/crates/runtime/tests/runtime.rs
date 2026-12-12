use std::net::SocketAddr;
use std::sync::Arc;

use futures::StreamExt;
use novidia_agent::ChatProvider;
use novidia_agent::provider::{ChatRequest as AgentChatRequest, ProviderEvent, ToolSchema};
use novidia_agent::types::{ChatMessage, ContentBlock, Role};
use novidia_llm::{ChatRequest, LlmAdapter, LlmResult, ModelInfo, StreamEvent};
use novidia_runtime::{HarnessBuilder, LlmChatProvider};
use serde_json::Value;
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

struct FakeAdapter;

#[async_trait::async_trait]
impl LlmAdapter for FakeAdapter {
    fn id(&self) -> &str {
        "fake"
    }

    async fn models(&self) -> LlmResult<Vec<ModelInfo>> {
        Ok(vec![ModelInfo::new("fake-model")])
    }

    async fn stream(
        &self,
        _request: ChatRequest,
    ) -> LlmResult<novidia_llm::BoxStream<'static, StreamEvent>> {
        let events = vec![
            StreamEvent::TextDelta("hello".to_owned()),
            StreamEvent::ToolCall(novidia_llm::ToolCall::new(
                "call-1",
                "read_file",
                serde_json::json!({ "file_path": "a.txt" }),
            )),
            StreamEvent::Usage(novidia_llm::Usage::new(3, 4)),
            StreamEvent::Done {
                finish_reason: Some("stop".to_owned()),
            },
        ];
        Ok(Box::pin(futures::stream::iter(events)))
    }
}

#[tokio::test]
async fn maps_llm_stream_events_to_agent_events() {
    let provider = LlmChatProvider::new(Arc::new(FakeAdapter), "fake-model");
    let request = AgentChatRequest {
        model: Some("fake-model".to_owned()),
        messages: vec![ChatMessage::new(
            Role::User,
            vec![ContentBlock::Text {
                text: "read a.txt".to_owned(),
            }],
        )],
        tools: vec![ToolSchema {
            name: "read_file".to_owned(),
            description: "read".to_owned(),
            parameters: serde_json::json!({ "type": "object" }),
        }],
    };
    let mapped = LlmChatProvider::map_agent_request(&request).expect("request maps");
    assert_eq!(mapped.model, "fake-model");
    assert_eq!(mapped.messages[0].content, "read a.txt");
    assert_eq!(mapped.tools[0].name, "read_file");

    let mut stream = provider
        .stream(request)
        .await
        .expect("provider starts")
        .boxed();
    let mut events = Vec::new();
    while let Some(event) = stream.next().await {
        events.push(event.expect("event maps"));
    }
    assert!(matches!(events[0], ProviderEvent::TextDelta { .. }));
    assert!(matches!(events[1], ProviderEvent::ToolCall { .. }));
    assert!(matches!(events[2], ProviderEvent::Usage { .. }));
    assert!(matches!(events[3], ProviderEvent::Done));
}

#[tokio::test]
async fn unloads_plugins_and_releases_registered_tools() {
    let temp = tempdir().expect("tempdir");
    let harness = HarnessBuilder::new()
        .home(temp.path().join("home"))
        .workspace(temp.path().join("workspace"))
        .build()
        .await
        .expect("harness builds");
    assert!(harness.registry().is_loaded("tools"));
    assert!(
        harness
            .registry()
            .get::<novidia_agent::ToolRegistry>()
            .is_some()
    );
    harness
        .registry()
        .clone()
        .unload("tools")
        .expect("tools unload");
    assert!(
        harness
            .registry()
            .get::<novidia_agent::ToolRegistry>()
            .is_none()
    );
}

async fn start_fake_llm() -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("addr");
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buffer = [0_u8; 2048];
                while let Ok(read) = socket.read(&mut buffer).await {
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..read]);
                    if request.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                let request = String::from_utf8_lossy(&request);
                let path = request
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                if path == "/v1/models" {
                    let body = r#"{"data":[{"id":"fake-model"}]}"#;
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                } else {
                    let body = concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"olá\"},\"finish_reason\":null}]}\n\n",
                        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                        "data: [DONE]\n\n"
                    );
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                }
                let _ = socket.shutdown().await;
            });
        }
    });
    (address, task)
}

#[tokio::test]
async fn serves_real_agent_events_and_applies_interactive_skills() {
    let (llm_address, llm_task) = start_fake_llm().await;
    let temp = tempdir().expect("tempdir");
    let skills = temp.path().join("home/skills");
    let first = temp.path().join("workspace");
    let second = temp.path().join("second");
    let project_skills = second.join(".agents/skills");
    std::fs::create_dir_all(&project_skills).expect("project skills directory");
    std::fs::write(
        project_skills.join("review.md"),
        "---\nname: review\ndescription: Project review\n---\nCheck the regression first.",
    )
    .expect("write project skill");
    std::fs::write(
        second.join("notes with spaces.md"),
        "Evidence from the mentioned file.",
    )
    .expect("mention file");
    std::fs::write(
        second.join(".agents/hooks.json"),
        r#"{"onStop":["touch project-hook.marker"]}"#,
    )
    .expect("write project hook");
    std::fs::create_dir_all(&skills).expect("skill directory");
    std::fs::write(
        skills.join("review.md"),
        "---\nname: review\ndescription: Global review\n---\nGlobal review directions.",
    )
    .expect("write skill");
    let mut harness = HarnessBuilder::new()
        .home(temp.path().join("home"))
        .workspace(&first)
        .nvidia_base(format!("http://{llm_address}"))
        .model("fake-model")
        .build()
        .await
        .expect("harness builds");
    harness.start().await.expect("host starts");
    let base_url = harness.base_url().expect("base url").to_owned();
    let credential = harness.credential().expect("credential").to_owned();
    let client = reqwest::Client::new();

    let session: Value = client
        .post(format!("{base_url}/sessions"))
        .header("x-novidia-host-token", &credential)
        .json(&serde_json::json!({ "title": "Integration", "workspace": second }))
        .send()
        .await
        .expect("create session")
        .json()
        .await
        .expect("session json");
    let session_id = session["id"].as_str().expect("session id").to_owned();

    for (workspace, description) in [(&first, "Global review"), (&second, "Project review")] {
        let catalog: Value = client
            .get(format!("{base_url}/skills"))
            .query(&[("root", workspace.to_str().expect("workspace path"))])
            .header("x-novidia-host-token", &credential)
            .send()
            .await
            .expect("skill catalog")
            .json()
            .await
            .expect("catalog json");
        let review = catalog["skills"]
            .as_array()
            .expect("skills")
            .iter()
            .find(|skill| skill["name"] == "review")
            .expect("review skill");
        assert_eq!(review["description"], description);
    }

    let events = client
        .get(format!("{base_url}/sessions/{session_id}/events"))
        .header("x-novidia-host-token", &credential)
        .send()
        .await
        .expect("sse response");
    let send = client
        .post(format!("{base_url}/sessions/{session_id}/messages"))
        .header("x-novidia-host-token", &credential)
        .json(&serde_json::json!({ "text": r#"Use $review on @"notes with spaces.md""# }))
        .send()
        .await
        .expect("send message");
    assert!(send.status().is_success());

    let mut kinds = Vec::new();
    let mut stream = events
        .bytes_stream()
        .map(|chunk| chunk.map(|bytes| String::from_utf8_lossy(&bytes).to_string()));
    assert!(
        wait_for_event(&mut stream, &mut kinds, "agent.done").await,
        "{kinds:?}"
    );
    assert!(kinds.iter().any(|kind| kind == "assistant.delta"));
    assert!(kinds.iter().any(|kind| kind == "agent.done"));
    assert!(second.join("project-hook.marker").is_file());
    assert!(!first.join("project-hook.marker").exists());
    let detail: Value = client
        .get(format!("{base_url}/sessions/{session_id}"))
        .header("x-novidia-host-token", &credential)
        .send()
        .await
        .expect("session detail")
        .json()
        .await
        .expect("session detail json");
    assert!(
        detail["messages"]
            .as_array()
            .expect("messages")
            .iter()
            .any(|message| {
                message["text"].as_str().is_some_and(|text| {
                    text.contains("<skill_content name=\"review\">")
                        && text.contains("Check the regression first.")
                })
            })
    );
    assert!(
        detail["messages"]
            .as_array()
            .expect("messages")
            .iter()
            .any(|message| {
                message["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("Evidence from the mentioned file."))
            })
    );
    llm_task.abort();
}

/// Aguarda um novo evento SSE do tipo informado, acumulando os tipos vistos.
async fn wait_for_event(
    stream: &mut (impl futures::Stream<Item = reqwest::Result<String>> + Unpin),
    kinds: &mut Vec<String>,
    wanted: &str,
) -> bool {
    let already = kinds.iter().filter(|kind| *kind == wanted).count();
    let wait = async {
        let mut pending = String::new();
        loop {
            let Some(chunk) = stream.next().await else {
                return false;
            };
            let chunk = chunk.expect("sse chunk");
            pending.push_str(&chunk);
            while let Some(end) = pending.find('\n') {
                let line = pending[..end].to_owned();
                pending.drain(..=end);
                if let Some(kind) = line.trim().strip_prefix("event:") {
                    kinds.push(kind.trim().to_owned());
                }
            }
            if kinds.iter().filter(|kind| *kind == wanted).count() > already {
                return true;
            }
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(30), wait)
        .await
        .unwrap_or(false)
}

#[tokio::test]
async fn compact_command_is_handled_by_the_runtime() {
    let (llm_address, llm_task) = start_fake_llm().await;
    let temp = tempdir().expect("tempdir");
    let mut harness = HarnessBuilder::new()
        .home(temp.path().join("home"))
        .workspace(temp.path().join("workspace"))
        .nvidia_base(format!("http://{llm_address}"))
        .model("fake-model")
        .build()
        .await
        .expect("harness builds");
    harness.start().await.expect("host starts");
    let base_url = harness.base_url().expect("base url").to_owned();
    let credential = harness.credential().expect("credential").to_owned();
    let client = reqwest::Client::new();

    let session: Value = client
        .post(format!("{base_url}/sessions"))
        .header("x-novidia-host-token", &credential)
        .json(&serde_json::json!({ "title": "Compactação" }))
        .send()
        .await
        .expect("create session")
        .json()
        .await
        .expect("session json");
    let session_id = session["id"].as_str().expect("session id").to_owned();

    let events = client
        .get(format!("{base_url}/sessions/{session_id}/events"))
        .header("x-novidia-host-token", &credential)
        .send()
        .await
        .expect("sse response");
    let mut kinds = Vec::new();
    let mut stream = events
        .bytes_stream()
        .map(|chunk| chunk.map(|bytes| String::from_utf8_lossy(&bytes).to_string()));

    // Some histórico para que a compactação tenha o que resumir.
    for index in 0..4 {
        let send = client
            .post(format!("{base_url}/sessions/{session_id}/messages"))
            .header("x-novidia-host-token", &credential)
            .json(&serde_json::json!({ "text": format!("hello {index}") }))
            .send()
            .await
            .expect("send message");
        assert!(send.status().is_success());
        assert!(wait_for_event(&mut stream, &mut kinds, "agent.done").await);
    }

    let send = client
        .post(format!("{base_url}/sessions/{session_id}/messages"))
        .header("x-novidia-host-token", &credential)
        .json(&serde_json::json!({ "text": "/compact" }))
        .send()
        .await
        .expect("send compact command");
    assert!(send.status().is_success());
    assert!(wait_for_event(&mut stream, &mut kinds, "command.result").await);

    let detail: Value = client
        .get(format!("{base_url}/sessions/{session_id}"))
        .header("x-novidia-host-token", &credential)
        .send()
        .await
        .expect("session detail")
        .json()
        .await
        .expect("session detail json");
    let texts = detail["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter_map(|message| message["text"].as_str())
        .collect::<Vec<_>>();
    assert!(
        texts
            .iter()
            .any(|text| text.contains("Resumo da conversa anterior:")),
        "o histórico persistido traz o resumo: {texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text.contains("Histórico compactado")),
        "o comando informa o resultado: {texts:?}"
    );
    llm_task.abort();
}

#[tokio::test]
async fn endpoint_file_is_written_atomically_with_private_permissions_and_owned_cleanup() {
    let temp = tempdir().expect("tempdir");
    let mut harness = HarnessBuilder::new()
        .home(temp.path().join("home"))
        .workspace(temp.path().join("workspace"))
        .credential("fixed-test-token")
        .build()
        .await
        .expect("harness builds");
    harness.start().await.expect("host starts");

    let endpoint_path = temp.path().join("home").join("host.json");
    let endpoint = harness
        .write_endpoint(&endpoint_path)
        .expect("endpoint written");
    assert_eq!(endpoint.token, "fixed-test-token");
    assert!(!endpoint.instance_id.is_empty());
    assert_eq!(endpoint.protocol_version, 1);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&endpoint_path)
            .expect("endpoint metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    assert!(!novidia_runtime::Harness::remove_endpoint_if_owned(
        &endpoint_path,
        "other-instance"
    ));
    assert!(endpoint_path.exists());

    assert!(novidia_runtime::Harness::remove_endpoint_if_owned(
        &endpoint_path,
        &endpoint.instance_id
    ));
    assert!(!endpoint_path.exists());
}

#[test]
fn truncated_generations_report_the_provider_reason() {
    for reason in ["length", "max_tokens", "content_filter"] {
        let result = LlmChatProvider::map_stream_event(StreamEvent::Done {
            finish_reason: Some(reason.into()),
        });
        assert!(result.unwrap_err().to_string().contains(reason));
    }
}

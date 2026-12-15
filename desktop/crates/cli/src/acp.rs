//! ACP transport for clients that run the Ivvo harness over stdio.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use futures::StreamExt;
use ivvo_host::{
    MessageBlock, ModelInfo, QuestionAnswer, QuestionSummary, SessionDetail, SessionEvent,
    SessionState, SessionSummary,
};
use ivvo_sdk::acp::protocol::{JsonRpcRequest, PROTOCOL_VERSION};
use reqwest::{Client, Method, RequestBuilder, Url};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Stdout};
use tokio::sync::{Mutex, oneshot, watch};
use tokio::task::JoinSet;

type PendingRequests = Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>;

#[derive(Clone)]
struct Bridge {
    client: Client,
    base: Url,
    token: String,
    stdout: Arc<Mutex<Stdout>>,
    pending_requests: PendingRequests,
    models: Arc<Mutex<HashMap<String, String>>>,
}

pub(crate) async fn run(base: &str, token: &str) -> Result<()> {
    let bridge = Bridge {
        client: Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(60))
            .build()?,
        base: Url::parse(base)?,
        token: token.to_owned(),
        stdout: Arc::new(Mutex::new(tokio::io::stdout())),
        pending_requests: Arc::default(),
        models: Arc::default(),
    };
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut tasks = JoinSet::new();
    let mut turns = HashMap::<String, watch::Sender<bool>>::new();
    let mut supports_forms = false;
    loop {
        let line = tokio::select! {
            biased;
            Some(task) = tasks.join_next(), if !tasks.is_empty() => {
                let (session, result) = task?;
                turns.remove(&session);
                result?;
                continue;
            }
            line = lines.next_line() => match line? {
                Some(line) => line,
                None => break,
            },
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(raw) = serde_json::from_str::<Value>(&line) else {
            bridge.error(Value::Null, -32700, "Invalid JSON").await?;
            continue;
        };
        if raw.get("method").is_none() {
            if let Some(id) = raw["id"].as_str()
                && let Some(response) = bridge.pending_requests.lock().await.remove(id)
            {
                let _ = response.send(raw["result"].clone());
            }
            continue;
        }
        if raw.get("id").is_none() {
            if raw["method"] == "session/cancel"
                && let Some(session) = raw["params"]["sessionId"].as_str()
                && let Some(cancel) = turns.get(session)
            {
                let _ = cancel.send(true);
            }
            continue;
        }
        let Ok(request) = serde_json::from_value::<JsonRpcRequest>(raw) else {
            bridge.error(Value::Null, -32600, "Invalid request").await?;
            continue;
        };
        let params = request.params.unwrap_or_default();
        if request.method == "initialize" {
            supports_forms = params["clientCapabilities"]["elicitation"]["form"].is_object();
        }
        if request.method == "session/prompt" {
            let Some(session) = params["sessionId"].as_str() else {
                bridge
                    .error(request.id, -32602, "Missing sessionId")
                    .await?;
                continue;
            };
            if turns.contains_key(session) {
                bridge
                    .error(request.id, -32000, "Session already has an active prompt")
                    .await?;
                continue;
            }
            let (cancel, cancelled) = watch::channel(false);
            turns.insert(session.to_owned(), cancel);
            let session = session.to_owned();
            let bridge = bridge.clone();
            tasks.spawn(async move {
                let result = bridge
                    .prompt(&session, params, cancelled, supports_forms)
                    .await;
                (session, bridge.respond(request.id, result).await)
            });
        } else if matches!(
            request.method.as_str(),
            "initialize"
                | "authenticate"
                | "session/new"
                | "session/list"
                | "session/load"
                | "session/resume"
                | "session/close"
                | "session/set_config_option"
        ) {
            if request.method == "session/close"
                && let Some(cancel) = params["sessionId"].as_str().and_then(|id| turns.get(id))
            {
                let _ = cancel.send(true);
            }
            let result = bridge.request(&request.method, &params).await;
            bridge.respond(request.id, result).await?;
        } else {
            bridge.error(request.id, -32601, "Method not found").await?;
        }
    }
    for cancel in turns.values() {
        let _ = cancel.send(true);
    }
    let _ = tokio::time::timeout(Duration::from_secs(2), tasks.join_all()).await;
    Ok(())
}

impl Bridge {
    fn http(&self, method: Method, segments: &[&str]) -> RequestBuilder {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .expect("HTTP host URL")
            .pop_if_empty()
            .extend(segments);
        self.client
            .request(method, url)
            .header("x-ivvo-host-token", &self.token)
    }

    async fn write(&self, payload: Value) -> Result<()> {
        let mut line = serde_json::to_vec(&payload)?;
        line.push(b'\n');
        let mut stdout = self.stdout.lock().await;
        stdout.write_all(&line).await?;
        stdout.flush().await?;
        Ok(())
    }

    async fn error(&self, id: Value, code: i32, message: &str) -> Result<()> {
        self.write(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}))
            .await
    }

    async fn respond(&self, id: Value, response: Result<Value>) -> Result<()> {
        match response {
            Ok(result) => {
                self.write(json!({"jsonrpc":"2.0","id":id,"result":result}))
                    .await
            }
            Err(error) => self.error(id, -32000, &error.to_string()).await,
        }
    }

    async fn update(&self, session: &str, update: Value) -> Result<()> {
        self.write(json!({"jsonrpc":"2.0","method":"session/update",
            "params":{"sessionId":session,"update":update}}))
            .await
    }

    async fn detail(&self, session: &str) -> Result<SessionDetail> {
        Ok(self
            .http(Method::GET, &["sessions", session])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }

    async fn model_options(
        &self,
        requested: Option<&str>,
        selected: Option<&str>,
    ) -> Result<Value> {
        #[derive(serde::Deserialize)]
        struct Models {
            models: Vec<ModelInfo>,
        }
        let Models { models } = self
            .http(Method::GET, &["models"])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        if let Some(requested) = requested {
            ensure!(
                models.iter().any(|model| model.id == requested),
                "Unknown model: {requested}"
            );
        }
        let current = requested
            .or(selected)
            .or_else(|| {
                models
                    .iter()
                    .find(|model| model.default_model)
                    .map(|model| model.id.as_str())
            })
            .or_else(|| models.first().map(|model| model.id.as_str()));
        let Some(current) = current else {
            return Ok(json!([]));
        };
        let mut options: Vec<_> = models
            .iter()
            .map(|model| json!({"value":model.id,"name":model.name}))
            .collect();
        if !models.iter().any(|model| model.id == current) {
            options.push(json!({"value":current,"name":current}));
        }
        Ok(
            json!([{"id":"model","name":"Model","category":"model","type":"select",
            "currentValue":current,"options":options}]),
        )
    }

    async fn request(&self, method: &str, params: &Value) -> Result<Value> {
        let session = || params["sessionId"].as_str().context("Missing sessionId");
        match method {
            "initialize" => Ok(json!({
                "protocolVersion": PROTOCOL_VERSION,
                "agentInfo": {"name":"ivvo","title":"Ivvo","version":env!("CARGO_PKG_VERSION")},
                "agentCapabilities": {
                    "loadSession": true,
                    "sessionCapabilities": {"list":{},"resume":{},"close":{}},
                    "promptCapabilities": {"embeddedContext":true}
                },
                "authMethods": []
            })),
            "authenticate" => Ok(json!({})),
            "session/close" => {
                self.models.lock().await.remove(session()?);
                Ok(json!({}))
            }
            "session/new" => {
                let cwd = params["cwd"].as_str().context("Missing cwd")?;
                ensure!(Path::new(cwd).is_absolute(), "cwd must be absolute");
                let config = self.model_options(None, None).await?;
                let detail: SessionDetail = self
                    .http(Method::POST, &["sessions"])
                    .json(&json!({"workspace":cwd,"model":config[0]["currentValue"]}))
                    .send()
                    .await?
                    .error_for_status()?
                    .json()
                    .await?;
                self.configure(&detail.summary.id, &config).await?;
                Ok(json!({"sessionId": detail.summary.id, "configOptions":config}))
            }
            "session/list" => {
                #[derive(serde::Deserialize)]
                struct Sessions {
                    sessions: Vec<SessionSummary>,
                }
                let Sessions { sessions } = self
                    .http(Method::GET, &["sessions"])
                    .send()
                    .await?
                    .error_for_status()?
                    .json()
                    .await?;
                let cwd = params["cwd"].as_str();
                let sessions: Vec<_> = sessions
                    .into_iter()
                    .filter_map(|session| {
                        let workspace = session
                            .workspace
                            .filter(|path| Path::new(path).is_absolute())?;
                        if cwd.is_some_and(|cwd| Path::new(cwd) != Path::new(&workspace)) {
                            return None;
                        }
                        Some(json!({"sessionId":session.id,"cwd":workspace,
                        "title":session.title,"updatedAt":session.updated_at}))
                    })
                    .collect();
                Ok(json!({"sessions":sessions}))
            }
            "session/load" | "session/resume" => {
                let id = session()?;
                let detail = self.detail(id).await?;
                let config = self
                    .model_options(None, detail.summary.model.as_deref())
                    .await?;
                if method == "session/load" {
                    for message in detail.messages {
                        let kind = match message.role.as_str() {
                            "user" => "user_message_chunk",
                            "assistant" => "agent_message_chunk",
                            "tool" => "",
                            _ => continue,
                        };
                        if message.blocks.is_empty() && !kind.is_empty() {
                            self.chunk(id, kind, &message.text).await?;
                        }
                        for block in message.blocks {
                            match block {
                                MessageBlock::Text { text } if !kind.is_empty() => {
                                    self.chunk(id, kind, &text).await?
                                }
                                MessageBlock::Reasoning { text } => {
                                    self.chunk(id, "agent_thought_chunk", &text).await?
                                }
                                MessageBlock::ToolCall {
                                    call_id,
                                    name,
                                    arguments,
                                    summary,
                                } => {
                                    let title = summary.as_ref().map_or(name.as_str(), |summary| {
                                        summary.human_title.as_str()
                                    });
                                    let risk =
                                        summary.as_ref().map(|summary| summary.risk_level.as_str());
                                    self.tool_call(id, &call_id, title, risk, &arguments)
                                        .await?;
                                }
                                MessageBlock::ToolResult {
                                    call_id,
                                    content,
                                    is_error,
                                } => {
                                    self.tool_result(id, &call_id, &content, is_error).await?;
                                }
                                _ => {}
                            }
                        }
                    }
                }
                self.configure(id, &config).await?;
                Ok(json!({"configOptions":config}))
            }
            "session/set_config_option" => {
                let id = session()?;
                ensure!(
                    params["configId"] == "model",
                    "Unknown configuration option"
                );
                let model = params["value"].as_str().context("Missing model value")?;
                self.detail(id).await?;
                let config = self.model_options(Some(model), None).await?;
                // Model overrides are connection-local, like the ACP session itself.
                self.models
                    .lock()
                    .await
                    .insert(id.to_owned(), model.to_owned());
                Ok(json!({"configOptions":config}))
            }
            _ => unreachable!(),
        }
    }

    async fn configure(&self, session: &str, config: &Value) -> Result<()> {
        if let Some(model) = config[0]["currentValue"].as_str() {
            self.models
                .lock()
                .await
                .insert(session.to_owned(), model.to_owned());
        }
        self.update(
            session,
            json!({"sessionUpdate":"available_commands_update","availableCommands":[
                {"name":"help","description":"List Ivvo commands"},
                {"name":"compact","description":"Compact the conversation"}
            ]}),
        )
        .await
    }

    async fn chunk(&self, session: &str, kind: &str, text: &str) -> Result<()> {
        if !text.is_empty() {
            self.update(
                session,
                json!({"sessionUpdate":kind,"content":{"type":"text","text":text}}),
            )
            .await?;
        }
        Ok(())
    }

    async fn prompt(
        &self,
        id: &str,
        params: Value,
        mut cancelled: watch::Receiver<bool>,
        supports_forms: bool,
    ) -> Result<Value> {
        let blocks = params["prompt"]
            .as_array()
            .context("Missing prompt blocks")?;
        let text = blocks
            .iter()
            .map(|block| match block["type"].as_str() {
                Some("text") => block["text"].as_str().context("Missing text"),
                Some("resource") => block["resource"]["text"]
                    .as_str()
                    .or_else(|| block["text"].as_str())
                    .context("Only embedded text resources are supported"),
                Some("resource_link") => block["uri"].as_str().context("Missing resource URI"),
                _ => bail!("Unsupported ACP prompt content"),
            })
            .collect::<Result<Vec<_>>>()?
            .join("\n");
        let detail = self.detail(id).await?;
        ensure!(
            !matches!(
                detail.summary.state,
                SessionState::Running | SessionState::WaitingApproval
            ),
            "Session already has an active turn"
        );
        let mut events = self
            .http(Method::GET, &["sessions", id, "events"])
            .send()
            .await?
            .error_for_status()?
            .bytes_stream();
        let model = self
            .models
            .lock()
            .await
            .get(id)
            .cloned()
            .or(detail.summary.model);
        let message: Value = self
            .http(Method::POST, &["sessions", id, "messages"])
            .json(&json!({"text":text,"model":model}))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let mut buffer = Vec::new();
        let mut started = false;
        let mut ready = false;
        let mut cancel_sent = false;
        loop {
            if ready && !cancel_sent && *cancelled.borrow() {
                self.http(Method::POST, &["sessions", id, "cancel"])
                    .send()
                    .await?
                    .error_for_status()?;
                cancel_sent = true;
            }
            let chunk = tokio::select! {
                _ = cancelled.changed(), if ready && !cancel_sent => continue,
                chunk = events.next() => chunk.context("Harness event stream ended during prompt")??,
            };
            buffer.extend_from_slice(&chunk);
            while let Some(end) = buffer.iter().position(|byte| *byte == b'\n') {
                let line: Vec<_> = buffer.drain(..=end).collect();
                let Some(payload) = line.strip_prefix(b"data:") else {
                    continue;
                };
                let event: SessionEvent = serde_json::from_slice(payload)?;
                let data = event.data;
                // The host replays older events before switching to the live stream.
                if !started {
                    if data.get("messageId") != message.get("messageId")
                        || data["messageId"].is_null()
                    {
                        continue;
                    }
                    started = event.kind == "agent.started" || event.kind == "agent.error";
                    if !started {
                        continue;
                    }
                }
                match event.kind.as_str() {
                    "agent.ready" => {
                        ready = true;
                        if *cancelled.borrow() && !cancel_sent {
                            self.http(Method::POST, &["sessions", id, "cancel"])
                                .send()
                                .await?
                                .error_for_status()?;
                            cancel_sent = true;
                        }
                    }
                    "assistant.delta" | "command.result" => {
                        self.chunk(
                            id,
                            "agent_message_chunk",
                            data["text"].as_str().unwrap_or_default(),
                        )
                        .await?;
                    }
                    "tool.called" => {
                        self.tool_call(
                            id,
                            data["id"].as_str().context("Missing tool call ID")?,
                            data["humanTitle"]
                                .as_str()
                                .or(data["name"].as_str())
                                .unwrap_or("Tool"),
                            data["riskLevel"].as_str(),
                            &data["arguments"],
                        )
                        .await?;
                    }
                    "tool.result" => {
                        self.tool_result(
                            id,
                            data["id"].as_str().context("Missing tool call ID")?,
                            data["text"].as_str().unwrap_or_default(),
                            data["isError"] == true,
                        )
                        .await?;
                    }
                    // This event comes from the resolver after registering the approval.
                    "approval.requested" if data["requestReady"] == true && !cancel_sent => {
                        self.permission(id, &data, &mut cancelled).await?
                    }
                    "question.requested" if supports_forms && !cancel_sent => {
                        self.question(id, data, &mut cancelled).await?;
                    }
                    "agent.done" => {
                        let reason = match data["reason"].as_str() {
                            Some("Cancelled") => "cancelled",
                            Some("MaxIterations") => "max_turn_requests",
                            _ => "end_turn",
                        };
                        return Ok(json!({"stopReason":reason}));
                    }
                    "agent.error" => {
                        bail!("{}", data["message"].as_str().unwrap_or("Harness error"))
                    }
                    _ => {}
                }
            }
        }
    }

    async fn tool_call(
        &self,
        session: &str,
        call: &str,
        title: &str,
        risk: Option<&str>,
        input: &Value,
    ) -> Result<()> {
        self.update(
            session,
            json!({"sessionUpdate":"tool_call","toolCallId":call,"title":title,
            "kind":tool_kind(risk),"status":"in_progress","rawInput":input}),
        )
        .await
    }

    async fn tool_result(&self, session: &str, call: &str, text: &str, failed: bool) -> Result<()> {
        let status = if failed { "failed" } else { "completed" };
        self.update(
            session,
            json!({"sessionUpdate":"tool_call_update","toolCallId":call,
            "status":status,"rawOutput":text,
            "content":[{"type":"content","content":{"type":"text","text":text}}]}),
        )
        .await
    }

    async fn permission(
        &self,
        session: &str,
        data: &Value,
        cancelled: &mut watch::Receiver<bool>,
    ) -> Result<()> {
        if *cancelled.borrow() {
            return Ok(());
        }
        let approval = data["id"].as_str().context("Missing approval ID")?;
        let response = self.ask_client(
            format!("ivvo-permission-{session}-{approval}"),
            "session/request_permission",
            json!({"sessionId":session,
                "toolCall":{"toolCallId":data["callId"].as_str().unwrap_or(approval),
                    "title":data["humanTitle"].as_str().or(data["tool"].as_str()).unwrap_or("Tool"),
                    "kind":tool_kind(data["riskLevel"].as_str()),"rawInput":data["arguments"]},
                "options":[
                    {"optionId":"approve","name":"Allow once","kind":"allow_once"},
                    {"optionId":"allow_session","name":"Allow for this session","kind":"allow_always"},
                    {"optionId":"deny","name":"Reject","kind":"reject_once"}
                ]}),
            cancelled,
            Some(Duration::from_secs(60)),
        ).await?;
        if *cancelled.borrow() {
            return Ok(());
        }
        let decision = match response.as_ref().and_then(|value| {
            (value["outcome"]["outcome"] == "selected")
                .then(|| value["outcome"]["optionId"].as_str())
                .flatten()
        }) {
            Some("approve") => "approve",
            Some("allow_session") => "allow_session",
            _ => "deny",
        };
        let response = self
            .http(Method::POST, &["approvals", approval])
            .json(&json!({"sessionId":session,"decision":decision}))
            .send()
            .await?;
        if !matches!(
            response.status(),
            reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::CONFLICT
        ) {
            response.error_for_status()?;
        }
        Ok(())
    }

    async fn ask_client(
        &self,
        id: String,
        method: &str,
        params: Value,
        cancelled: &mut watch::Receiver<bool>,
        timeout: Option<Duration>,
    ) -> Result<Option<Value>> {
        if *cancelled.borrow() {
            return Ok(None);
        }
        let (sender, receiver) = oneshot::channel();
        self.pending_requests
            .lock()
            .await
            .insert(id.clone(), sender);
        let sent = self
            .write(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await;
        let response = if sent.is_ok() {
            let answer = async {
                match timeout {
                    Some(timeout) => tokio::time::timeout(timeout, receiver)
                        .await
                        .ok()
                        .and_then(Result::ok),
                    None => receiver.await.ok(),
                }
            };
            tokio::select! {
                biased;
                _ = cancelled.changed() => None,
                response = answer => response,
            }
        } else {
            None
        };
        self.pending_requests.lock().await.remove(&id);
        sent?;
        Ok(response)
    }

    async fn question(
        &self,
        session: &str,
        data: Value,
        cancelled: &mut watch::Receiver<bool>,
    ) -> Result<()> {
        let id = data["id"].as_str().context("Missing question ID")?;
        let questions: Vec<QuestionSummary> = serde_json::from_value(data["questions"].clone())?;
        let required: Vec<_> = questions.iter().map(|question| &question.id).collect();
        let mut properties = serde_json::Map::new();
        for question in &questions {
            let mut field = match (question.options.is_empty(), question.multi_select) {
                (true, _) => json!({"type":"string"}),
                (false, true) => {
                    json!({"type":"array","items":{"type":"string","enum":question.options}})
                }
                (false, false) => json!({"type":"string","enum":question.options}),
            };
            field["title"] = json!(question.header.as_deref().unwrap_or(&question.question));
            field["description"] = json!(question.question);
            properties.insert(question.id.clone(), field);
        }
        let answer = self
            .ask_client(
                format!("ivvo-question-{id}"),
                "elicitation/create",
                json!({"mode":"form","sessionId":session,"message":"Ivvo needs your input",
                "requestedSchema":{"type":"object","properties":properties,"required":required}}),
                cancelled,
                data["timeoutSeconds"].as_u64().map(Duration::from_secs),
            )
            .await?;
        if *cancelled.borrow() {
            return Ok(());
        }
        let mut answers = Vec::new();
        if let Some(answer) = answer.filter(|value| value["action"] == "accept") {
            for question in questions {
                let value = &answer["content"][&question.id];
                let custom = if question.options.is_empty() {
                    value.as_str().map(str::to_owned)
                } else {
                    None
                };
                let selected = question
                    .options
                    .into_iter()
                    .filter(|option| {
                        value == option.as_str()
                            || value.as_array().is_some_and(|values| {
                                values.iter().any(|selected| selected == option.as_str())
                            })
                    })
                    .collect();
                answers.push(QuestionAnswer {
                    id: question.id,
                    selected,
                    custom,
                });
            }
        }
        let response = self
            .http(Method::POST, &["questions", id, "answer"])
            .json(&json!({"answers":answers}))
            .send()
            .await?;
        if response.status() != reqwest::StatusCode::NOT_FOUND {
            response.error_for_status()?;
        }
        Ok(())
    }
}

fn tool_kind(risk: Option<&str>) -> &'static str {
    match risk {
        Some("read") => "read",
        Some("edit") => "edit",
        Some("command") => "execute",
        Some("destructive") => "delete",
        _ => "other",
    }
}

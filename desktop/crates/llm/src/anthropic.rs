use std::collections::VecDeque;
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::StreamExt;
use reqwest::Response;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::{Map, Value};

use crate::error::{LlmError, LlmResult};
use crate::http::{AdapterConfig, build_client, endpoint, ensure_success, get_json, post_json};
use crate::stream::SseSource;
use crate::types::{ChatRequest, Message, MessageRole, ModelInfo, StreamEvent, ToolCall, Usage};
use crate::{BoxStream, LlmAdapter};

/// Default number of output tokens sent when the request does not specify one.
const DEFAULT_MAX_TOKENS: u32 = 4096;

/// Adapter for Anthropic-compatible Messages APIs.
#[derive(Debug, Clone)]
pub struct AnthropicAdapter {
    id: String,
    client: reqwest::Client,
    base_url: String,
    api_key: Option<String>,
    config: AdapterConfig,
}

impl AnthropicAdapter {
    pub const DEFAULT_BASE_URL: &'static str = "https://api.anthropic.com";
    pub const DEFAULT_ID: &'static str = "anthropic";
    pub const API_VERSION: &'static str = "2023-06-01";

    pub fn new(base_url: impl Into<String>, api_key: Option<String>) -> LlmResult<Self> {
        Self::with_config(base_url, api_key, AdapterConfig::default())
    }

    /// Adapter for the public Anthropic API.
    pub fn anthropic(api_key: Option<String>) -> LlmResult<Self> {
        Self::new(Self::DEFAULT_BASE_URL, api_key)
    }

    pub fn with_config(
        base_url: impl Into<String>,
        api_key: Option<String>,
        config: AdapterConfig,
    ) -> LlmResult<Self> {
        let client = build_client(&config)?;
        Ok(Self {
            id: Self::DEFAULT_ID.to_owned(),
            client,
            base_url: base_url.into(),
            api_key,
            config,
        })
    }

    pub fn with_adapter_id(mut self, id: impl Into<String>) -> Self {
        self.id = id.into();
        self
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn auth_headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            CONTENT_TYPE,
            "application/json".parse().expect("static header"),
        );
        headers.insert(ACCEPT, "application/json".parse().expect("static header"));
        headers.insert(
            "anthropic-version",
            HeaderValue::from_static(Self::API_VERSION),
        );
        if let Some(key) = &self.api_key {
            let value = HeaderValue::from_str(key);
            if let Ok(value) = value {
                headers.insert("x-api-key", value);
            }
        }
        headers
    }

    async fn request(&self, request: &ChatRequest, accept: &'static str) -> LlmResult<Response> {
        let body = anthropic_body(request);
        let mut headers = self.auth_headers();
        headers.insert(ACCEPT, accept.parse().expect("static header"));
        let url = endpoint(&self.base_url, "/v1/messages");
        let response =
            post_json(&self.client, &self.id, &url, &headers, &body, &self.config).await?;
        ensure_success(&self.id, response).await
    }

    async fn list_models(&self) -> LlmResult<Vec<ModelInfo>> {
        let headers = self.auth_headers();
        let url = endpoint(&self.base_url, "/v1/models");
        let response = get_json(&self.client, &self.id, &url, &headers, &self.config).await?;
        let response = ensure_success(&self.id, response).await?;
        let body: Value = response.json().await.map_err(|error| {
            LlmError::invalid_response(&self.id, format!("invalid models payload: {error}"))
        })?;
        Ok(crate::openai::parse_models(&body))
    }
}

#[async_trait]
impl LlmAdapter for AnthropicAdapter {
    fn id(&self) -> &str {
        &self.id
    }

    async fn models(&self) -> LlmResult<Vec<ModelInfo>> {
        self.list_models().await
    }

    async fn stream(&self, request: ChatRequest) -> LlmResult<BoxStream<'static, StreamEvent>> {
        if !request.stream {
            let response = self.request(&request, "application/json").await?;
            return Ok(non_stream_events(&self.id, response).await);
        }
        let response = self.request(&request, "text/event-stream").await?;
        Ok(anthropic_events(
            self.id.clone(),
            response,
            self.config.stream_idle_timeout,
        ))
    }
}

fn anthropic_content(message: &Message) -> Value {
    match message.role {
        MessageRole::Assistant if !message.tool_calls.is_empty() => {
            let mut blocks = Vec::new();
            if !message.content.is_empty() {
                blocks.push(serde_json::json!({
                    "type": "text",
                    "text": message.content,
                }));
            }
            for call in &message.tool_calls {
                blocks.push(serde_json::json!({
                    "type": "tool_use",
                    "id": call.id,
                    "name": call.name,
                    "input": call.arguments,
                }));
            }
            Value::Array(blocks)
        }
        MessageRole::Tool => serde_json::json!([{
            "type": "tool_result",
            "tool_use_id": message.tool_call_id.clone().unwrap_or_default(),
            "content": message.content,
        }]),
        _ => Value::String(message.content.clone()),
    }
}

/// Builds the Anthropic-compatible request body.
///
/// Anthropic keeps system prompts outside the message list and expects tool
/// results as `user` messages holding `tool_result` blocks. The Messages API
/// has no `reasoning_effort` field, so that option is not projected.
pub(crate) fn anthropic_body(request: &ChatRequest) -> Value {
    let mut body = Map::new();
    body.insert("model".to_owned(), Value::String(request.model.clone()));

    let system: Vec<String> = request
        .messages
        .iter()
        .filter(|message| message.role == MessageRole::System)
        .map(|message| message.content.clone())
        .collect();
    if !system.is_empty() {
        body.insert("system".to_owned(), Value::String(system.join("\n\n")));
    }

    let messages: Vec<Value> = request
        .messages
        .iter()
        .filter(|message| message.role != MessageRole::System)
        .map(|message| {
            let role = match message.role {
                MessageRole::Assistant => "assistant",
                _ => "user",
            };
            serde_json::json!({ "role": role, "content": anthropic_content(message) })
        })
        .collect();
    body.insert("messages".to_owned(), Value::Array(messages));
    body.insert(
        "max_tokens".to_owned(),
        Value::from(request.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS)),
    );
    body.insert("stream".to_owned(), Value::Bool(request.stream));
    if let Some(temperature) = request.temperature {
        body.insert("temperature".to_owned(), Value::from(temperature));
    }
    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                let mut definition = Map::new();
                definition.insert("name".to_owned(), Value::String(tool.name.clone()));
                if let Some(description) = &tool.description {
                    definition.insert("description".to_owned(), Value::String(description.clone()));
                }
                definition.insert("input_schema".to_owned(), tool.parameters.clone());
                Value::Object(definition)
            })
            .collect();
        body.insert("tools".to_owned(), Value::Array(tools));
    }
    Value::Object(body)
}

async fn non_stream_events(adapter: &str, response: Response) -> BoxStream<'static, StreamEvent> {
    let events = match response.json::<Value>().await {
        Ok(body) => decode_completion(&body),
        Err(error) => vec![StreamEvent::Error(format!(
            "invalid completion payload: {error}"
        ))],
    };
    let _ = adapter;
    futures::stream::iter(events).boxed()
}

fn decode_completion(body: &Value) -> Vec<StreamEvent> {
    let mut events = Vec::new();
    if let Some(error) = body.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("upstream error");
        events.push(StreamEvent::Error(message.to_owned()));
        return events;
    }
    if let Some(blocks) = body.get("content").and_then(Value::as_array) {
        for block in blocks {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    let text = block
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if !text.is_empty() {
                        events.push(StreamEvent::TextDelta(text.to_owned()));
                    }
                }
                Some("tool_use") => {
                    let id = block.get("id").and_then(Value::as_str).unwrap_or_default();
                    let name = block
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let arguments = block
                        .get("input")
                        .cloned()
                        .unwrap_or_else(|| Value::Object(Map::new()));
                    events.push(StreamEvent::ToolCall(ToolCall::new(id, name, arguments)));
                }
                _ => {}
            }
        }
    }
    if let Some(usage) = body.get("usage") {
        let prompt_tokens = usage
            .get("input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;
        let completion_tokens = usage
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;
        events.push(StreamEvent::Usage(Usage {
            prompt_tokens,
            completion_tokens,
            total_tokens: prompt_tokens.saturating_add(completion_tokens),
        }));
    }
    events.push(StreamEvent::Done {
        finish_reason: body
            .get("stop_reason")
            .and_then(Value::as_str)
            .map(str::to_owned),
    });
    events
}

#[derive(Debug, Default)]
struct BlockAccumulator {
    kind: Option<BlockKind>,
    id: String,
    name: String,
    partial_json: String,
    flushed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Text,
    ToolUse,
}

struct AnthropicState {
    source: SseSource,
    queue: VecDeque<StreamEvent>,
    blocks: Vec<(u64, BlockAccumulator)>,
    input_tokens: u32,
    output_tokens: u32,
    finish_reason: Option<String>,
    done: bool,
}

impl AnthropicState {
    fn block_mut(&mut self, index: u64) -> &mut BlockAccumulator {
        if let Some(position) = self.blocks.iter().position(|(key, _)| *key == index) {
            return &mut self.blocks[position].1;
        }
        self.blocks.push((index, BlockAccumulator::default()));
        let last = self.blocks.len() - 1;
        &mut self.blocks[last].1
    }

    fn flush_tool_blocks(&mut self) {
        let mut calls = Vec::new();
        for (_, block) in self.blocks.iter_mut() {
            if block.flushed || block.kind != Some(BlockKind::ToolUse) {
                continue;
            }
            block.flushed = true;
            let raw = block.partial_json.trim();
            let arguments = if raw.is_empty() {
                Value::Object(Map::new())
            } else {
                serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_owned()))
            };
            calls.push(StreamEvent::ToolCall(ToolCall::new(
                block.id.clone(),
                block.name.clone(),
                arguments,
            )));
        }
        self.queue.extend(calls);
    }

    fn finish(&mut self) {
        if self.done {
            return;
        }
        self.flush_tool_blocks();
        if self.input_tokens > 0 || self.output_tokens > 0 {
            self.queue.push_back(StreamEvent::Usage(Usage {
                prompt_tokens: self.input_tokens,
                completion_tokens: self.output_tokens,
                total_tokens: self.input_tokens.saturating_add(self.output_tokens),
            }));
        }
        self.queue.push_back(StreamEvent::Done {
            finish_reason: self.finish_reason.clone(),
        });
        self.done = true;
    }

    fn on_event(&mut self, event: &crate::sse::SseEvent) {
        let data = event.data.trim();
        if data.is_empty() {
            return;
        }
        let payload: Value = match serde_json::from_str(data) {
            Ok(payload) => payload,
            Err(error) => {
                self.queue
                    .push_back(StreamEvent::Error(format!("invalid SSE payload: {error}")));
                self.done = true;
                return;
            }
        };

        match payload
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "message_start" => {
                if let Some(usage) = payload
                    .get("message")
                    .and_then(|message| message.get("usage"))
                {
                    self.input_tokens = usage
                        .get("input_tokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0) as u32;
                    self.output_tokens = usage
                        .get("output_tokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0) as u32;
                }
            }
            "content_block_start" => {
                let index = payload.get("index").and_then(Value::as_u64).unwrap_or(0);
                let block = payload.get("content_block");
                let kind = match block
                    .and_then(|block| block.get("type"))
                    .and_then(Value::as_str)
                {
                    Some("tool_use") => Some(BlockKind::ToolUse),
                    Some("text") => Some(BlockKind::Text),
                    _ => None,
                };
                let accumulator = self.block_mut(index);
                accumulator.kind = kind;
                if let Some(id) = block
                    .and_then(|block| block.get("id"))
                    .and_then(Value::as_str)
                {
                    accumulator.id = id.to_owned();
                }
                if let Some(name) = block
                    .and_then(|block| block.get("name"))
                    .and_then(Value::as_str)
                {
                    accumulator.name = name.to_owned();
                }
            }
            "content_block_delta" => {
                let index = payload.get("index").and_then(Value::as_u64).unwrap_or(0);
                let delta = payload.get("delta");
                match delta
                    .and_then(|delta| delta.get("type"))
                    .and_then(Value::as_str)
                {
                    Some("text_delta") => {
                        let text = delta
                            .and_then(|delta| delta.get("text"))
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        if !text.is_empty() {
                            self.queue
                                .push_back(StreamEvent::TextDelta(text.to_owned()));
                        }
                    }
                    Some("input_json_delta") => {
                        if let Some(partial) = delta
                            .and_then(|delta| delta.get("partial_json"))
                            .and_then(Value::as_str)
                        {
                            self.block_mut(index).partial_json.push_str(partial);
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let index = payload.get("index").and_then(Value::as_u64).unwrap_or(0);
                let kind = self.block_mut(index).kind;
                if kind == Some(BlockKind::ToolUse) {
                    self.flush_tool_blocks();
                }
            }
            "message_delta" => {
                if let Some(reason) = payload
                    .get("delta")
                    .and_then(|delta| delta.get("stop_reason"))
                    .and_then(Value::as_str)
                {
                    self.finish_reason = Some(reason.to_owned());
                }
                if let Some(usage) = payload.get("usage") {
                    if let Some(output_tokens) = usage.get("output_tokens").and_then(Value::as_u64)
                    {
                        self.output_tokens = output_tokens as u32;
                    }
                    if let Some(input_tokens) = usage.get("input_tokens").and_then(Value::as_u64) {
                        self.input_tokens = input_tokens as u32;
                    }
                }
            }
            "message_stop" => {
                self.finish();
            }
            "error" => {
                let message = payload
                    .get("error")
                    .and_then(|error| error.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("upstream stream error");
                self.queue.push_back(StreamEvent::Error(message.to_owned()));
                self.done = true;
            }
            _ => {}
        }
    }
}

/// Converts an Anthropic-compatible SSE body into a stream of domain events.
pub(crate) fn anthropic_events(
    adapter: String,
    response: Response,
    idle_timeout: Option<Duration>,
) -> BoxStream<'static, StreamEvent> {
    let state = AnthropicState {
        source: SseSource::new(response, adapter.clone(), idle_timeout),
        queue: VecDeque::new(),
        blocks: Vec::new(),
        input_tokens: 0,
        output_tokens: 0,
        finish_reason: None,
        done: false,
    };
    futures::stream::unfold(state, |mut state| async move {
        loop {
            if let Some(event) = state.queue.pop_front() {
                return Some((event, state));
            }
            if state.done {
                return None;
            }
            match state.source.next_event().await {
                Ok(Some(event)) => state.on_event(&event),
                Ok(None) if state.finish_reason.is_some() => state.finish(),
                Ok(None) => {
                    state.queue.push_back(StreamEvent::Error("unexpected EOF antes do evento terminal".into()));
                    state.done = true;
                }
                Err(error) => {
                    state.queue.push_back(StreamEvent::Error(error.to_string()));
                    state.done = true;
                }
            }
        }
    })
    .boxed()
}

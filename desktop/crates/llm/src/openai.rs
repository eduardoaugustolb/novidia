use std::collections::VecDeque;

use async_trait::async_trait;
use futures::stream::StreamExt;
use reqwest::Response;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::{Map, Value};

use crate::error::{LlmError, LlmResult};
use crate::http::{AdapterConfig, build_client, endpoint, ensure_success, get_json, post_json};
use crate::stream::SseSource;
use crate::types::{ChatRequest, Message, MessageRole, ModelInfo, StreamEvent, ToolCall, Usage};
use crate::{BoxStream, LlmAdapter};

/// Adapter for OpenAI-compatible chat completion APIs.
#[derive(Debug, Clone)]
pub struct OpenAiAdapter {
    id: String,
    client: reqwest::Client,
    base_url: String,
    api_key: Option<String>,
    config: AdapterConfig,
}

impl OpenAiAdapter {
    pub const DEFAULT_BASE_URL: &'static str = "https://api.openai.com";
    pub const DEFAULT_ID: &'static str = "openai";

    /// Creates an adapter for `base_url`; the API key is optional for local gateways.
    pub fn new(base_url: impl Into<String>, api_key: Option<String>) -> LlmResult<Self> {
        Self::with_config(base_url, api_key, AdapterConfig::default())
    }

    /// Adapter for the public OpenAI API.
    pub fn openai(api_key: Option<String>) -> LlmResult<Self> {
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

    /// Overrides the adapter identifier reported by [`LlmAdapter::id`].
    pub fn with_adapter_id(mut self, id: impl Into<String>) -> Self {
        self.id = id.into();
        self
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn config(&self) -> &AdapterConfig {
        &self.config
    }

    fn auth_headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            CONTENT_TYPE,
            "application/json".parse().expect("static header"),
        );
        headers.insert(ACCEPT, "application/json".parse().expect("static header"));
        if let Some(key) = &self.api_key {
            let value = HeaderValue::from_str(&format!("Bearer {key}"));
            if let Ok(value) = value {
                headers.insert(AUTHORIZATION, value);
            }
        }
        headers
    }

    async fn request(&self, request: &ChatRequest, accept: &'static str) -> LlmResult<Response> {
        let body = openai_body(request);
        let mut headers = self.auth_headers();
        headers.insert(ACCEPT, accept.parse().expect("static header"));
        let url = endpoint(&self.base_url, "/v1/chat/completions");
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
        Ok(parse_models(&body))
    }
}

#[async_trait]
impl LlmAdapter for OpenAiAdapter {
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
        Ok(openai_events(
            self.id.clone(),
            response,
            self.config.stream_idle_timeout,
        ))
    }
}

/// Parses an OpenAI-compatible `/v1/models` payload.
pub(crate) fn parse_models(body: &Value) -> Vec<ModelInfo> {
    let entries = body
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| body.as_array());
    let Some(entries) = entries else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            let id = entry
                .get("id")
                .or_else(|| entry.get("name"))
                .and_then(Value::as_str)?;
            let context_length = entry
                .get("context_length")
                .or_else(|| entry.get("context_window"))
                .or_else(|| entry.get("max_model_len"))
                .and_then(Value::as_u64)
                .map(|value| value as u32);
            let owned_by = entry
                .get("owned_by")
                .and_then(Value::as_str)
                .map(str::to_owned);
            Some(ModelInfo {
                id: id.to_owned(),
                context_length,
                owned_by,
            })
        })
        .collect()
}

fn openai_message(message: &Message) -> Value {
    let mut object = Map::new();
    object.insert(
        "role".to_owned(),
        Value::String(message.role.as_str().to_owned()),
    );
    if message.role == MessageRole::Assistant && !message.tool_calls.is_empty() {
        object.insert("content".to_owned(), Value::Null);
    } else {
        object.insert("content".to_owned(), Value::String(message.content.clone()));
    }
    if let Some(tool_call_id) = &message.tool_call_id {
        object.insert(
            "tool_call_id".to_owned(),
            Value::String(tool_call_id.clone()),
        );
    }
    if !message.tool_calls.is_empty() {
        let calls: Vec<Value> = message
            .tool_calls
            .iter()
            .map(|call| {
                // Keep rejected tool calls and their results replayable. The
                // agent still sees the original arguments when executing a call.
                let arguments = call.arguments_json();
                let arguments = if serde_json::from_str::<Value>(&arguments)
                    .is_ok_and(|value| value.is_object())
                {
                    arguments
                } else {
                    "{}".to_owned()
                };
                serde_json::json!({
                    "id": call.id,
                    "type": "function",
                    "function": {
                        "name": call.name,
                        "arguments": arguments,
                    }
                })
            })
            .collect();
        object.insert("tool_calls".to_owned(), Value::Array(calls));
    }
    Value::Object(object)
}

fn openai_tool(tool: &crate::types::ToolDefinition) -> Value {
    let mut function = Map::new();
    function.insert("name".to_owned(), Value::String(tool.name.clone()));
    if let Some(description) = &tool.description {
        function.insert("description".to_owned(), Value::String(description.clone()));
    }
    function.insert("parameters".to_owned(), tool.parameters.clone());
    serde_json::json!({ "type": "function", "function": Value::Object(function) })
}

/// Builds the OpenAI-compatible request body.
///
/// The body is deterministic (the JSON object keys are sorted), so two
/// identical requests produce the same bytes. The local proxy relies on that
/// to answer a request that is already in flight with the same generation.
pub(crate) fn openai_body(request: &ChatRequest) -> Value {
    let mut body = Map::new();
    body.insert("model".to_owned(), Value::String(request.model.clone()));
    body.insert(
        "messages".to_owned(),
        Value::Array(request.messages.iter().map(openai_message).collect()),
    );
    body.insert("stream".to_owned(), Value::Bool(request.stream));
    if request.stream {
        body.insert(
            "stream_options".to_owned(),
            serde_json::json!({ "include_usage": true }),
        );
    }
    if let Some(temperature) = request.temperature {
        body.insert("temperature".to_owned(), Value::from(temperature));
    }
    if let Some(max_tokens) = request.max_tokens {
        body.insert("max_tokens".to_owned(), Value::from(max_tokens));
    }
    if let Some(effort) = request.reasoning_effort {
        body.insert(
            "reasoning_effort".to_owned(),
            Value::String(
                serde_json::to_value(effort)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_default(),
            ),
        );
    }
    if !request.tools.is_empty() {
        body.insert(
            "tools".to_owned(),
            Value::Array(request.tools.iter().map(openai_tool).collect()),
        );
    }
    Value::Object(body)
}

async fn non_stream_events(adapter: &str, response: Response) -> BoxStream<'static, StreamEvent> {
    let events = match response.json::<Value>().await {
        Ok(body) => decode_completion(adapter, &body),
        Err(error) => vec![StreamEvent::Error(format!(
            "invalid completion payload: {error}"
        ))],
    };
    futures::stream::iter(events).boxed()
}

fn decode_completion(adapter: &str, body: &Value) -> Vec<StreamEvent> {
    let mut events = Vec::new();
    if let Some(error) = body.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("upstream error");
        events.push(StreamEvent::Error(message.to_owned()));
        return events;
    }
    let Some(choice) = body
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
    else {
        events.push(StreamEvent::Error(
            "completion payload has no choices".to_owned(),
        ));
        return events;
    };
    let message = choice.get("message");
    let content = message
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !content.is_empty() {
        events.push(StreamEvent::TextDelta(content.to_owned()));
    }
    if let Some(calls) = message
        .and_then(|message| message.get("tool_calls"))
        .and_then(Value::as_array)
    {
        for call in calls {
            let function = call.get("function");
            let id = call.get("id").and_then(Value::as_str).unwrap_or_default();
            let name = function
                .and_then(|function| function.get("name"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let arguments = function
                .and_then(|function| function.get("arguments"))
                .and_then(Value::as_str)
                .unwrap_or("{}");
            events.push(StreamEvent::ToolCall(ToolCall::new(
                id,
                name,
                serde_json::from_str(arguments)
                    .unwrap_or_else(|_| Value::String(arguments.to_owned())),
            )));
        }
    }
    if let Some(usage) = body.get("usage").and_then(parse_usage) {
        events.push(StreamEvent::Usage(usage));
    }
    let finish_reason = choice
        .get("finish_reason")
        .and_then(Value::as_str)
        .map(str::to_owned);
    events.push(StreamEvent::Done { finish_reason });
    let _ = adapter;
    events
}

fn parse_usage(value: &Value) -> Option<Usage> {
    let prompt_tokens = value
        .get("prompt_tokens")
        .or_else(|| value.get("input_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let completion_tokens = value
        .get("completion_tokens")
        .or_else(|| value.get("output_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let total_tokens = value
        .get("total_tokens")
        .and_then(Value::as_u64)
        .map(|value| value as u32)
        .unwrap_or_else(|| prompt_tokens.saturating_add(completion_tokens));
    Some(Usage {
        prompt_tokens,
        completion_tokens,
        total_tokens,
    })
}

#[derive(Debug, Default)]
struct ToolAccumulator {
    id: String,
    name: String,
    arguments: String,
    flushed: bool,
}

struct OpenAiState {
    source: SseSource,
    queue: VecDeque<StreamEvent>,
    tools: Vec<(u64, ToolAccumulator)>,
    finish_reason: Option<String>,
    done: bool,
}

impl OpenAiState {
    fn tool_mut(&mut self, index: u64) -> &mut ToolAccumulator {
        if let Some(position) = self.tools.iter().position(|(key, _)| *key == index) {
            return &mut self.tools[position].1;
        }
        self.tools.push((index, ToolAccumulator::default()));
        let last = self.tools.len() - 1;
        &mut self.tools[last].1
    }

    fn flush_tools(&mut self) {
        let mut calls = Vec::new();
        for (_, accumulator) in self.tools.iter_mut() {
            if accumulator.flushed {
                continue;
            }
            accumulator.flushed = true;
            let raw = accumulator.arguments.trim();
            let arguments = if raw.is_empty() {
                Value::Object(Map::new())
            } else {
                serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_owned()))
            };
            calls.push(StreamEvent::ToolCall(ToolCall::new(
                accumulator.id.clone(),
                accumulator.name.clone(),
                arguments,
            )));
        }
        self.queue.extend(calls);
    }

    fn finish(&mut self) {
        if self.done {
            return;
        }
        self.flush_tools();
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
        if data == "[DONE]" {
            self.finish();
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

        if let Some(error) = payload.get("error") {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("upstream stream error");
            self.queue.push_back(StreamEvent::Error(message.to_owned()));
            self.done = true;
            return;
        }

        if let Some(usage) = payload.get("usage").and_then(parse_usage) {
            self.queue.push_back(StreamEvent::Usage(usage));
        }

        let Some(choices) = payload.get("choices").and_then(Value::as_array) else {
            return;
        };
        for choice in choices {
            if let Some(delta) = choice.get("delta") {
                let content = delta
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if !content.is_empty() {
                    self.queue
                        .push_back(StreamEvent::TextDelta(content.to_owned()));
                }
                if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                    for call in calls {
                        let index = call.get("index").and_then(Value::as_u64).unwrap_or(0);
                        let accumulator = self.tool_mut(index);
                        if let Some(id) = call.get("id").and_then(Value::as_str) {
                            accumulator.id = id.to_owned();
                        }
                        if let Some(name) = call
                            .get("function")
                            .and_then(|function| function.get("name"))
                            .and_then(Value::as_str)
                        {
                            accumulator.name = name.to_owned();
                        }
                        if let Some(arguments) = call
                            .get("function")
                            .and_then(|function| function.get("arguments"))
                            .and_then(Value::as_str)
                        {
                            accumulator.arguments.push_str(arguments);
                        }
                    }
                }
            }
            if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
                self.finish_reason = Some(reason.to_owned());
                self.flush_tools();
            }
        }
    }
}

/// Converts an OpenAI-compatible SSE body into a stream of domain events.
pub(crate) fn openai_events(
    adapter: String,
    response: Response,
    idle_timeout: Option<std::time::Duration>,
) -> BoxStream<'static, StreamEvent> {
    let state = OpenAiState {
        source: SseSource::new(response, adapter.clone(), idle_timeout),
        queue: VecDeque::new(),
        tools: Vec::new(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replays_malformed_tool_arguments_as_json_objects() {
        let malformed = "{\"command\":";
        let valid = "{ \"query\": \"docs\" }";
        let message = Message::assistant("").with_tool_calls(vec![
            ToolCall::new("bad", "command", Value::String(malformed.to_owned())),
            ToolCall::new("good", "lookup", Value::String(valid.to_owned())),
        ]);

        let wire = openai_message(&message);
        assert_eq!(wire["tool_calls"][0]["id"], "bad");
        assert_eq!(wire["tool_calls"][0]["function"]["arguments"], "{}");
        assert_eq!(wire["tool_calls"][1]["function"]["arguments"], valid);
        assert_eq!(message.tool_calls[0].arguments, malformed);
        assert_eq!(
            openai_message(&Message::tool("bad", "Invalid arguments"))["tool_call_id"],
            "bad"
        );
    }
}

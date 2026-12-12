use std::sync::Arc;

use async_trait::async_trait;
use futures::StreamExt;
use novidia_agent::provider::{
    ChatProvider, ChatRequest as AgentChatRequest, ProviderError, ProviderEvent, ToolSchema,
};
use novidia_agent::types::{ChatMessage, ContentBlock, Role, ToolCall as AgentToolCall};
use novidia_host::{HostError, ModelInfo, ModelProvider};
use novidia_llm::{
    ChatRequest, LlmAdapter, Message, MessageRole, StreamEvent, ToolCall, ToolDefinition,
};

#[derive(Clone)]
pub struct LlmChatProvider {
    adapter: Arc<dyn LlmAdapter>,
    default_model: String,
}

impl LlmChatProvider {
    pub fn new(adapter: Arc<dyn LlmAdapter>, default_model: impl Into<String>) -> Self {
        Self {
            adapter,
            default_model: default_model.into(),
        }
    }

    pub fn adapter(&self) -> &Arc<dyn LlmAdapter> {
        &self.adapter
    }

    pub fn default_model(&self) -> &str {
        &self.default_model
    }

    pub fn map_agent_request(request: &AgentChatRequest) -> Result<ChatRequest, ProviderError> {
        let model = request
            .model
            .clone()
            .ok_or_else(|| ProviderError::Request("agent request has no model".to_owned()))?;
        let mut tools: Vec<ToolDefinition> = request.tools.iter().map(map_tool_schema).collect();
        tools.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(ChatRequest {
            model,
            messages: request.messages.iter().map(map_message).collect(),
            tools,
            temperature: None,
            reasoning_effort: None,
            max_tokens: None,
            stream: true,
        })
    }

    pub fn map_stream_event(event: StreamEvent) -> Result<ProviderEvent, ProviderError> {
        match event {
            StreamEvent::TextDelta(text) => Ok(ProviderEvent::TextDelta { text }),
            StreamEvent::ToolCall(call) => Ok(ProviderEvent::ToolCall {
                call: AgentToolCall::new(call.id, call.name, call.arguments),
            }),
            StreamEvent::Usage(usage) => Ok(ProviderEvent::Usage {
                usage: novidia_agent::provider::Usage {
                    prompt_tokens: usage.prompt_tokens,
                    completion_tokens: usage.completion_tokens,
                },
            }),
            StreamEvent::Done { finish_reason } => match finish_reason.as_deref() {
                None
                | Some(
                    "stop" | "tool_calls" | "function_call" | "end_turn" | "tool_use"
                    | "stop_sequence",
                ) => Ok(ProviderEvent::Done),
                Some(reason @ ("length" | "max_tokens" | "model_length")) => {
                    Err(ProviderError::OutputLimit(reason.into()))
                }
                Some(reason) => Err(ProviderError::Stream(format!(
                    "Geração interrompida pelo provedor ({reason})."
                ))),
            },
            StreamEvent::Error(message) => Err(ProviderError::Stream(message)),
        }
    }
}

#[async_trait]
impl ChatProvider for LlmChatProvider {
    fn id(&self) -> &str {
        self.adapter.id()
    }

    async fn stream(
        &self,
        request: AgentChatRequest,
    ) -> Result<
        futures::stream::BoxStream<'static, Result<ProviderEvent, ProviderError>>,
        ProviderError,
    > {
        let mut request = LlmChatProvider::map_agent_request(&request)?;
        if request.model.trim().is_empty() {
            request.model = self.default_model.clone();
        }
        let stream = self
            .adapter
            .stream(request)
            .await
            .map_err(|error| ProviderError::Request(error.to_string()))?;
        let mapped = stream.map(LlmChatProvider::map_stream_event);
        Ok(Box::pin(mapped))
    }
}

fn map_message(message: &ChatMessage) -> Message {
    let role = match message.role {
        Role::System => MessageRole::System,
        Role::User => MessageRole::User,
        Role::Assistant => MessageRole::Assistant,
        Role::Tool => MessageRole::Tool,
    };
    let mut content = String::new();
    let mut tool_calls = Vec::new();
    let mut tool_call_id = None;
    for block in &message.content {
        match block {
            ContentBlock::Text { text } => content.push_str(text),
            ContentBlock::ToolCall { call } => tool_calls.push(ToolCall::new(
                call.id.clone(),
                call.name.clone(),
                call.arguments.clone(),
            )),
            ContentBlock::ToolResult { result } => {
                tool_call_id = Some(result.call_id.clone());
                content.push_str(&result.text());
            }
        }
    }
    Message {
        role,
        content,
        tool_call_id,
        tool_calls,
    }
}

fn map_tool_schema(schema: &ToolSchema) -> ToolDefinition {
    ToolDefinition {
        name: schema.name.clone(),
        description: Some(schema.description.clone()),
        parameters: schema.parameters.clone(),
    }
}

#[derive(Clone)]
pub struct ModelProviderImpl {
    adapter: Arc<dyn LlmAdapter>,
}

impl ModelProviderImpl {
    pub fn new(adapter: Arc<dyn LlmAdapter>) -> Self {
        Self { adapter }
    }
}

#[async_trait]
impl ModelProvider for ModelProviderImpl {
    async fn list(&self) -> Result<Vec<ModelInfo>, HostError> {
        let models = self
            .adapter
            .models()
            .await
            .map_err(|error| HostError::Unavailable(error.to_string()))?;
        Ok(models
            .into_iter()
            .map(|model| ModelInfo {
                id: model.id.clone(),
                name: model.id,
                provider: self.adapter.id().to_owned(),
                default_model: false,
            })
            .collect())
    }
}

use std::sync::Arc;

use async_trait::async_trait;
use futures::StreamExt;
use ivvo_agent::provider::{
    ChatProvider, ChatRequest as AgentChatRequest, ProviderError, ProviderEvent, ToolSchema,
};
use ivvo_agent::types::{ChatMessage, ContentBlock, Role, ToolCall as AgentToolCall};
use ivvo_host::{HostError, ModelInfo, ModelProvider};
use ivvo_llm::{
    ChatRequest, LlmAdapter, Message, MessageRole, ModelInfo as LlmModelInfo, ReasoningEffort,
    StreamEvent, ToolCall, ToolDefinition,
};

#[derive(Clone)]
pub struct LlmChatProvider {
    adapter: Arc<dyn LlmAdapter>,
    default_model: String,
    models_cache: Arc<tokio::sync::OnceCell<Vec<LlmModelInfo>>>,
}

impl LlmChatProvider {
    pub fn new(adapter: Arc<dyn LlmAdapter>, default_model: impl Into<String>) -> Self {
        Self {
            adapter,
            default_model: default_model.into(),
            models_cache: Arc::new(tokio::sync::OnceCell::new()),
        }
    }

    async fn cached_models(&self) -> &Vec<LlmModelInfo> {
        let adapter = Arc::clone(&self.adapter);
        self.models_cache
            .get_or_init(|| async move { adapter.models().await.unwrap_or_default() })
            .await
    }

    async fn model_info(&self, model: &str) -> Option<LlmModelInfo> {
        self.cached_models()
            .await
            .iter()
            .find(|info| info.id == model)
            .cloned()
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
            messages: request
                .messages
                .iter()
                .flat_map(map_message)
                .collect::<Vec<_>>(),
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
                usage: ivvo_agent::provider::Usage {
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

/// Output budget derived from the model's context window: an eighth of the
/// window, clamped to a sane range for agent replies.
pub(crate) fn default_max_tokens_for_context(context_length: u32) -> u32 {
    (context_length / 8)
        .clamp(1024, 16_384)
        .min(context_length / 2)
}

/// Reasoning effort for model families known to accept the parameter.
///
/// The local catalogs carry no capability flag for it, so this stays a
/// conservative name heuristic instead of sending the parameter everywhere.
pub(crate) fn default_reasoning_effort_for_model(model: &str) -> Option<ReasoningEffort> {
    let lower = model.to_ascii_lowercase();
    const REASONING_HINTS: [&str; 9] = [
        "deepseek-r1",
        "qwq",
        "o1-",
        "o3-",
        "o4-",
        "gpt-5",
        "reasoning",
        "thinking",
        "magistral",
    ];
    REASONING_HINTS
        .iter()
        .any(|hint| lower.contains(hint))
        .then_some(ReasoningEffort::Medium)
}

#[async_trait]
impl ChatProvider for LlmChatProvider {
    fn id(&self) -> &str {
        self.adapter.id()
    }

    async fn model_context_length(&self, model: &str) -> Option<u32> {
        self.model_info(model)
            .await
            .and_then(|info| info.context_length)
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
        // Defaults derivados do modelo: sem isso o caminho Anthropic caía
        // no teto fixo de 4096 tokens e o OpenAI omitia o limite (default do
        // provedor), truncando raciocínio longo em silêncio.
        if request.max_tokens.is_none() || request.reasoning_effort.is_none() {
            if let Some(info) = self.model_info(&request.model).await {
                if request.max_tokens.is_none()
                    && let Some(context_length) = info.context_length
                {
                    request.max_tokens = Some(default_max_tokens_for_context(context_length));
                }
            }
            if request.reasoning_effort.is_none() {
                request.reasoning_effort = default_reasoning_effort_for_model(&request.model);
            }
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

fn map_message(message: &ChatMessage) -> Vec<Message> {
    let role = match message.role {
        Role::System => MessageRole::System,
        Role::User => MessageRole::User,
        Role::Assistant => MessageRole::Assistant,
        Role::Tool => MessageRole::Tool,
    };
    // Cada ToolResult vira a própria mensagem com o próprio tool_call_id:
    // concatenar vários resultados num content só (ficando com o último id)
    // embaralhava respostas para provedores estritos.
    let mut messages = Vec::new();
    let mut content = String::new();
    let mut tool_calls: Vec<ToolCall> = Vec::new();
    let has_pending = |content: &String, tool_calls: &Vec<ToolCall>| {
        !content.is_empty() || !tool_calls.is_empty()
    };
    for block in &message.content {
        match block {
            ContentBlock::Text { text } => content.push_str(text),
            ContentBlock::ToolCall { call } => tool_calls.push(ToolCall::new(
                call.id.clone(),
                call.name.clone(),
                call.arguments.clone(),
            )),
            ContentBlock::ToolResult { result } => {
                if has_pending(&content, &tool_calls) {
                    messages.push(Message {
                        role,
                        content: std::mem::take(&mut content),
                        tool_call_id: None,
                        tool_calls: std::mem::take(&mut tool_calls),
                    });
                }
                messages.push(Message {
                    role: MessageRole::Tool,
                    content: result.text(),
                    tool_call_id: Some(result.call_id.clone()),
                    tool_calls: Vec::new(),
                });
            }
        }
    }
    if has_pending(&content, &tool_calls) || messages.is_empty() {
        messages.push(Message {
            role,
            content,
            tool_call_id: None,
            tool_calls,
        });
    }
    messages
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
    default_model: Option<String>,
}

impl ModelProviderImpl {
    pub fn new(adapter: Arc<dyn LlmAdapter>) -> Self {
        Self {
            adapter,
            default_model: None,
        }
    }

    pub fn with_default_model(mut self, model: String) -> Self {
        self.default_model = Some(model);
        self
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
                default_model: self.default_model.as_deref() == Some(model.id.as_str()),
                name: model.id,
                provider: self.adapter.id().to_owned(),
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::{default_max_tokens_for_context, default_reasoning_effort_for_model};
    use ivvo_llm::ReasoningEffort;

    #[test]
    fn max_tokens_deriva_da_janela_do_modelo() {
        assert_eq!(default_max_tokens_for_context(200_000), 16_384);
        assert_eq!(default_max_tokens_for_context(128_000), 16_000);
        assert_eq!(default_max_tokens_for_context(32_000), 4_000);
        assert_eq!(default_max_tokens_for_context(8_000), 1_024);
    }

    #[test]
    fn reasoning_so_para_familias_conhecidas() {
        assert_eq!(
            default_reasoning_effort_for_model("deepseek-ai/DeepSeek-R1"),
            Some(ReasoningEffort::Medium)
        );
        assert_eq!(
            default_reasoning_effort_for_model("meta/llama-3.1-70b"),
            None
        );
        assert_eq!(default_reasoning_effort_for_model("fake-model"), None);
    }

    #[test]
    fn varios_resultados_viram_mensagens_separadas_com_ids_proprios() {
        use ivvo_agent::provider::ChatRequest as AgentChatRequest;
        use ivvo_agent::types::{ChatMessage, ContentBlock, Role, ToolCallResult};

        let request = AgentChatRequest {
            model: Some("fake-model".to_owned()),
            messages: vec![ChatMessage::new(
                Role::Tool,
                vec![
                    ContentBlock::ToolResult {
                        result: ToolCallResult::success("call-1", vec![ContentBlock::text("um")]),
                    },
                    ContentBlock::ToolResult {
                        result: ToolCallResult::success("call-2", vec![ContentBlock::text("dois")]),
                    },
                ],
            )],
            tools: Vec::new(),
        };

        let mapped = super::LlmChatProvider::map_agent_request(&request).expect("request maps");

        assert_eq!(mapped.messages.len(), 2);
        assert_eq!(mapped.messages[0].tool_call_id.as_deref(), Some("call-1"));
        assert_eq!(mapped.messages[0].content, "um");
        assert_eq!(mapped.messages[1].tool_call_id.as_deref(), Some("call-2"));
        assert_eq!(mapped.messages[1].content, "dois");
    }
}

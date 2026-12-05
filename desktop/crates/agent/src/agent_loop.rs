//! The agent loop: LLM → tool calls → results → LLM, until a final answer.

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use serde_json::Value;
use thiserror::Error;

use crate::approval::{
    ApprovalPolicy, ApprovalResolver, DEFAULT_APPROVAL_TIMEOUT, resolve_with_timeout,
};
use crate::cancel::CancellationToken;
use crate::compaction::{CompactionError, Compactor};
use crate::provider::{ChatProvider, ChatRequest, ProviderError, ProviderEvent};
use crate::registry::ToolRegistry;
use crate::schema::{ArgumentError, parse_tool_arguments, validate_tool_arguments};
use crate::session::{SessionError, SessionSink};
use crate::types::{
    ApprovalDecision, ApprovalRequest, ChatMessage, ContentBlock, FinishReason, Role, SessionEvent,
    ToolCall, ToolCallResult,
};

/// Errors raised by the agent loop.
#[derive(Debug, Error)]
pub enum AgentError {
    #[error("provider failed: {0}")]
    Provider(#[from] ProviderError),
    #[error("session failed: {0}")]
    Session(#[from] SessionError),
    #[error("compaction failed: {0}")]
    Compaction(#[from] CompactionError),
    #[error("tool arguments are invalid: {0}")]
    Arguments(#[from] ArgumentError),
}

/// Configuration of the agent loop.
#[derive(Debug, Clone)]
pub struct AgentLoopConfig {
    /// Maximum number of LLM round-trips in one run.
    pub max_iterations: usize,
    /// Timeout applied to every approval question.
    pub approval_timeout: Duration,
    /// Model forwarded to the provider.
    pub model: Option<String>,
}

impl Default for AgentLoopConfig {
    fn default() -> Self {
        Self {
            max_iterations: 16,
            approval_timeout: DEFAULT_APPROVAL_TIMEOUT,
            model: None,
        }
    }
}

/// Outcome of one run.
#[derive(Debug, Clone)]
pub struct RunOutcome {
    pub reason: FinishReason,
    pub iterations: usize,
    pub final_message: Option<ChatMessage>,
}

/// The agent loop.
pub struct AgentLoop {
    session: Arc<dyn SessionSink>,
    provider: Arc<dyn ChatProvider>,
    tools: ToolRegistry,
    approval_policy: ApprovalPolicy,
    approval_resolver: Option<Arc<dyn ApprovalResolver>>,
    compactor: Option<Compactor>,
    config: AgentLoopConfig,
    cancellation: CancellationToken,
}

impl AgentLoop {
    pub fn new(
        session: Arc<dyn SessionSink>,
        provider: Arc<dyn ChatProvider>,
        tools: ToolRegistry,
        approval_policy: ApprovalPolicy,
    ) -> Self {
        Self {
            session,
            provider,
            tools,
            approval_policy,
            approval_resolver: None,
            compactor: None,
            config: AgentLoopConfig::default(),
            cancellation: CancellationToken::new(),
        }
    }

    /// Resolver used by the `AlwaysAsk` policy.
    pub fn with_approval_resolver(mut self, resolver: Arc<dyn ApprovalResolver>) -> Self {
        self.approval_resolver = Some(resolver);
        self
    }

    /// Compactor applied before every request.
    pub fn with_compactor(mut self, compactor: Compactor) -> Self {
        self.compactor = Some(compactor);
        self
    }

    pub fn with_config(mut self, config: AgentLoopConfig) -> Self {
        self.config = config;
        self
    }

    /// Token that cancels the run from the outside.
    pub fn cancellation_token(&self) -> CancellationToken {
        self.cancellation.clone()
    }

    /// Tool registry used by the loop.
    pub fn tools(&self) -> &ToolRegistry {
        &self.tools
    }

    /// Runs the loop until the model answers, the budget ends or the run is
    /// cancelled.
    pub async fn run(&self) -> Result<RunOutcome, AgentError> {
        let max_iterations = self.config.max_iterations.max(1);

        for iteration in 1..=max_iterations {
            if self.cancellation.is_cancelled() {
                self.emit_finished(FinishReason::Cancelled).await?;
                return Ok(RunOutcome {
                    reason: FinishReason::Cancelled,
                    iterations: iteration - 1,
                    final_message: None,
                });
            }

            if let Some(compactor) = &self.compactor {
                compactor
                    .compact_if_needed(self.session.as_ref(), Some(&self.provider))
                    .await?;
            }

            let history = self.session.history().await?;
            let request = ChatRequest {
                model: self.config.model.clone(),
                messages: history,
                tools: self.tools.schemas(),
            };

            let Some((text, tool_calls)) = self.consume_stream(request).await? else {
                self.emit_finished(FinishReason::Cancelled).await?;
                return Ok(RunOutcome {
                    reason: FinishReason::Cancelled,
                    iterations: iteration,
                    final_message: None,
                });
            };

            let mut content = Vec::new();
            if !text.is_empty() {
                content.push(ContentBlock::text(text.clone()));
            }
            for call in &tool_calls {
                content.push(ContentBlock::ToolCall { call: call.clone() });
            }
            let assistant = ChatMessage::new(Role::Assistant, content);
            self.session.append(assistant.clone()).await?;

            if tool_calls.is_empty() {
                self.emit_finished(FinishReason::Completed).await?;
                return Ok(RunOutcome {
                    reason: FinishReason::Completed,
                    iterations: iteration,
                    final_message: Some(assistant),
                });
            }

            for call in tool_calls {
                if self.cancellation.is_cancelled() {
                    self.emit_finished(FinishReason::Cancelled).await?;
                    return Ok(RunOutcome {
                        reason: FinishReason::Cancelled,
                        iterations: iteration,
                        final_message: None,
                    });
                }
                self.execute_tool_call(&call).await?;
            }
        }

        self.emit_finished(FinishReason::MaxIterations).await?;
        Ok(RunOutcome {
            reason: FinishReason::MaxIterations,
            iterations: max_iterations,
            final_message: None,
        })
    }

    async fn consume_stream(
        &self,
        request: ChatRequest,
    ) -> Result<Option<(String, Vec<ToolCall>)>, AgentError> {
        let mut stream = self.provider.stream(request).await?;
        let mut text = String::new();
        let mut tool_calls = Vec::new();

        loop {
            let next = tokio::select! {
                biased;
                _ = self.cancellation.cancelled() => return Ok(None),
                event = stream.next() => event,
            };

            let Some(event) = next else {
                break;
            };

            match event {
                Ok(ProviderEvent::TextDelta { text: delta }) => {
                    text.push_str(&delta);
                    self.session
                        .emit(SessionEvent::TextDelta { text: delta })
                        .await?;
                }
                Ok(ProviderEvent::ToolCall { call }) => tool_calls.push(call),
                Ok(ProviderEvent::Usage { .. }) => {}
                Ok(ProviderEvent::Done) => break,
                Err(error) => return Err(AgentError::Provider(error)),
            }
        }

        Ok(Some((text, tool_calls)))
    }

    async fn execute_tool_call(&self, call: &ToolCall) -> Result<(), AgentError> {
        self.session
            .emit(SessionEvent::ToolCall { call: call.clone() })
            .await?;

        let result = match self.resolve_tool(call).await {
            Ok(result) => result,
            Err(error) => ToolCallResult::failure(
                call.id.clone(),
                vec![ContentBlock::text(error.to_string())],
            ),
        };

        self.session
            .emit(SessionEvent::ToolResult {
                result: result.clone(),
            })
            .await?;
        self.session
            .append(ChatMessage::tool_result(result))
            .await?;
        Ok(())
    }

    /// Resolves and executes one tool call, returning its structured result.
    async fn resolve_tool(&self, call: &ToolCall) -> Result<ToolCallResult, AgentError> {
        let Some(tool) = self.tools.get(&call.name) else {
            return Ok(ToolCallResult::failure(
                call.id.clone(),
                vec![ContentBlock::text(format!(
                    "ferramenta desconhecida: {}",
                    call.name
                ))],
            ));
        };

        let schema = tool.parameters_schema();
        let arguments = self.parse_arguments(call, &schema)?;

        if tool.requires_approval() {
            let decision = self.request_approval(call, tool.name()).await?;
            if !decision.is_approved() {
                let reason = match decision {
                    ApprovalDecision::Denied { reason } => {
                        reason.unwrap_or_else(|| "a execução da ferramenta foi negada".to_owned())
                    }
                    ApprovalDecision::Approved => String::new(),
                };
                return Ok(ToolCallResult::failure(
                    call.id.clone(),
                    vec![ContentBlock::text(format!("execução negada: {reason}"))],
                ));
            }
        }

        let context = crate::tool::ToolContext::new(call.id.clone(), self.cancellation.clone());
        match tool.execute(arguments, context).await {
            Ok(output) => {
                let mut result = ToolCallResult::success(call.id.clone(), output.content);
                result.metadata = output.metadata;
                Ok(result)
            }
            Err(error) => {
                let mut result = ToolCallResult::failure(
                    call.id.clone(),
                    vec![ContentBlock::text(error.message.clone())],
                );
                result.metadata = error.metadata;
                Ok(result)
            }
        }
    }

    fn parse_arguments(&self, call: &ToolCall, schema: &Value) -> Result<Value, AgentError> {
        match &call.arguments {
            Value::String(raw) => {
                let parsed = parse_tool_arguments(&call.name, raw, schema)?;
                Ok(parsed)
            }
            value => {
                let validated = validate_tool_arguments(&call.name, value.clone(), schema)?;
                Ok(validated)
            }
        }
    }

    async fn request_approval(
        &self,
        call: &ToolCall,
        tool_name: &str,
    ) -> Result<ApprovalDecision, AgentError> {
        let resolver: Option<Arc<dyn ApprovalResolver>> = match &self.approval_policy {
            ApprovalPolicy::Auto => return Ok(ApprovalDecision::Approved),
            ApprovalPolicy::AlwaysAsk => self.approval_resolver.clone(),
            ApprovalPolicy::Callback(resolver) => Some(Arc::clone(resolver)),
        };

        let Some(resolver) = resolver else {
            return Ok(ApprovalDecision::denied(
                "nenhum aprovador configurado para esta política",
            ));
        };

        let request = ApprovalRequest {
            id: format!("approval-{}", call.id),
            tool_name: tool_name.to_owned(),
            call_id: Some(call.id.clone()),
            reason: None,
            arguments: Some(call.arguments.clone()),
        };

        self.session
            .emit(SessionEvent::ApprovalRequested {
                request: request.clone(),
            })
            .await?;

        let decision = resolve_with_timeout(
            resolver.as_ref(),
            request.clone(),
            self.config.approval_timeout,
        )
        .await;

        self.session
            .emit(SessionEvent::ApprovalResolved {
                request_id: request.id,
                decision: decision.clone(),
            })
            .await?;

        Ok(decision)
    }

    async fn emit_finished(&self, reason: FinishReason) -> Result<(), AgentError> {
        self.session.emit(SessionEvent::Finished { reason }).await?;
        Ok(())
    }
}

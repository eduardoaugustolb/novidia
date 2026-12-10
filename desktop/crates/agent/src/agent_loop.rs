//! The agent loop: LLM → tool calls → results → LLM, until a final answer.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use serde_json::Value;
use thiserror::Error;

use crate::approval::{
    ApprovalPolicy, ApprovalResolver, DEFAULT_APPROVAL_TIMEOUT, read_approval_mode,
    resolve_with_timeout, tool_auto_approved_in_mode,
};
use crate::cancel::CancellationToken;
use crate::compaction::{CompactionError, Compactor};
use crate::provider::{ChatProvider, ChatRequest, ProviderError, ProviderEvent};
use crate::registry::ToolRegistry;
use crate::schema::{
    ArgumentError, parse_tool_arguments, suggest_tool_name, validate_tool_arguments,
};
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

/// Retry and self-correction policy for the agent loop.
#[derive(Debug, Clone)]
pub struct RetryConfig {
    /// Maximum retries for transient provider/stream errors (429, 502, 503, 529, timeouts).
    pub max_provider_retries: u32,
    /// Initial backoff before the first retry.
    pub initial_backoff: Duration,
    /// Upper bound on exponential backoff.
    pub max_backoff: Duration,
    /// Maximum retries when the provider returns an empty response (no text, no tool calls).
    pub max_empty_retries: u32,
    /// Maximum recovery attempts when the provider reports context-length overflow.
    pub max_context_overflow_retries: u32,
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self {
            max_provider_retries: 3,
            initial_backoff: Duration::from_millis(350),
            max_backoff: Duration::from_secs(8),
            max_empty_retries: 1,
            max_context_overflow_retries: 2,
        }
    }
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
    /// Ask the model to investigate and plan for this run.
    pub plan_mode: bool,
    /// Intelligent retry and recovery policy.
    pub retry: RetryConfig,
}

impl Default for AgentLoopConfig {
    fn default() -> Self {
        Self {
            max_iterations: 32,
            approval_timeout: DEFAULT_APPROVAL_TIMEOUT,
            model: None,
            plan_mode: false,
            retry: RetryConfig::default(),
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
        let mut tool_attempts = HashMap::new();
        let mut blocked_rounds = 0;
        let mut observations = std::collections::HashSet::new();
        let mut stalled_rounds = 0;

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

            let mut history = self.session.history().await?;
            if stalled_rounds >= 2 {
                history.push(ChatMessage::system(
                    "As últimas rodadas de ferramentas repetiram observações ou falharam sem progresso. Use a evidência já obtida. Se ainda faltar algo, escolha uma ação materialmente diferente ou explique o bloqueio específico. Não declare trabalho ou verificações que não ocorreram.",
                ));
            }
            if self.config.plan_mode {
                history.push(ChatMessage::system(
                    "Plan mode: investigate with read-only actions and propose a concrete implementation plan. Do not modify files or other state.",
                ));
            }
            let mut tools = self.tools.schemas();
            tools.sort_by(|left, right| left.name.cmp(&right.name));
            let request = ChatRequest {
                model: self.config.model.clone(),
                messages: history,
                tools,
            };

            let Some((text, tool_calls)) = self.stream_with_retry(request).await? else {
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

            let mut all_blocked = true;
            let mut made_progress = false;
            let mut round_calls = std::collections::HashSet::new();
            for call in tool_calls {
                if self.cancellation.is_cancelled() {
                    self.emit_finished(FinishReason::Cancelled).await?;
                    return Ok(RunOutcome {
                        reason: FinishReason::Cancelled,
                        iterations: iteration,
                        final_message: None,
                    });
                }
                let mut arguments = self
                    .tools
                    .get(&call.name)
                    .and_then(|tool| self.parse_arguments(&call, &tool.parameters_schema()).ok())
                    .unwrap_or_else(|| call.arguments.clone());
                arguments.sort_all_objects();
                let key = match (call.name.as_str(), arguments.get("command").and_then(Value::as_str)) {
                    ("bash" | "run_command", Some(command)) => (
                        "run_command",
                        serde_json::json!([
                            command.trim(),
                            arguments.get("workdir").and_then(Value::as_str).unwrap_or(".")
                        ]).to_string(),
                    ),
                    _ => (call.name.as_str(), arguments.to_string()),
                };
                let signature = (key.0.to_owned(), key.1);
                let attempts = tool_attempts.entry(signature.clone()).or_insert(0);
                let blocked = *attempts >= 2 || !round_calls.insert(signature);
                if !blocked {
                    *attempts += 1;
                    all_blocked = false;
                }
                let result = self.execute_tool_call(&call, blocked).await?;
                if result.is_error {
                    continue;
                }
                if matches!(call.name.as_str(), "write_file" | "edit_file" | "move_file" | "delete_file" | "create_directory") {
                    tool_attempts.retain(|(name, _), _| !is_observation_tool(name));
                    observations.clear();
                    made_progress = true;
                } else if is_observation_tool(key.0) {
                    made_progress |= observations.insert((key.0.to_owned(), result.text()));
                } else {
                    made_progress = true;
                }
            }
            blocked_rounds = if all_blocked { blocked_rounds + 1 } else { 0 };
            stalled_rounds = if made_progress { 0 } else { stalled_rounds + 1 };
            if blocked_rounds >= 2 || stalled_rounds >= 4 {
                let text = "Turno interrompido pelo harness após chamadas repetidas ou falhas sem progresso. A tarefa ficou incompleta.";
                let message = ChatMessage::assistant(text);
                self.session.append(message.clone()).await?;
                self.session
                    .emit(SessionEvent::TextDelta { text: text.to_owned() })
                    .await?;
                self.emit_finished(FinishReason::ToolLoop).await?;
                return Ok(RunOutcome {
                    reason: FinishReason::ToolLoop,
                    iterations: iteration,
                    final_message: Some(message),
                });
            }
        }

        self.emit_finished(FinishReason::MaxIterations).await?;
        Ok(RunOutcome {
            reason: FinishReason::MaxIterations,
            iterations: max_iterations,
            final_message: None,
        })
    }

    async fn stream_with_retry(
        &self,
        mut request: ChatRequest,
    ) -> Result<Option<(String, Vec<ToolCall>)>, AgentError> {
        let mut transient_attempts: u32 = 0;
        let mut empty_attempts: u32 = 0;
        let mut overflow_attempts: u32 = 0;

        loop {
            match self.consume_stream(request.clone()).await {
                Ok(None) => return Ok(None),
                Ok(Some((text, tool_calls))) => {
                    if text.trim().is_empty()
                        && tool_calls.is_empty()
                        && empty_attempts < self.config.retry.max_empty_retries
                    {
                        empty_attempts += 1;
                        if !self.sleep_with_cancel(self.config.retry.initial_backoff).await {
                            return Ok(None);
                        }
                        continue;
                    }
                    return Ok(Some((text, tool_calls)));
                }
                Err(AgentError::Provider(error)) => {
                    match classify_provider_error(&error) {
                        ProviderFailureClass::Transient
                            if transient_attempts < self.config.retry.max_provider_retries =>
                        {
                            let delay = compute_backoff(
                                &self.config.retry,
                                transient_attempts,
                                &error.to_string(),
                            );
                            transient_attempts += 1;
                            if !self.sleep_with_cancel(delay).await {
                                return Ok(None);
                            }
                        }
                        ProviderFailureClass::ContextOverflow
                            if overflow_attempts
                                < self.config.retry.max_context_overflow_retries =>
                        {
                            overflow_attempts += 1;
                            let recovered = self
                                .recover_context_overflow(&mut request.messages, overflow_attempts)
                                .await?;
                            if !recovered {
                                return Err(AgentError::Provider(error));
                            }
                        }
                        _ => return Err(AgentError::Provider(error)),
                    }
                }
                Err(other) => return Err(other),
            }
        }
    }

    async fn recover_context_overflow(
        &self,
        messages: &mut Vec<ChatMessage>,
        attempt: u32,
    ) -> Result<bool, AgentError> {
        if attempt == 1
            && let Some(compactor) = &self.compactor
            && let Ok(outcome) = compactor
                .compact(self.session.as_ref(), messages.clone(), Some(&self.provider))
                .await
            && outcome.compacted
        {
            *messages = self.session.history().await?;
            return Ok(true);
        }

        // Fallback determinístico (JetBrains Observation Masking): mascara resultados
        // de ferramentas antigos mantendo os mais recentes para caber na janela.
        let keep_recent = if attempt <= 1 { 2 } else { 0 };
        let masked = mask_old_observations_in_place(messages, keep_recent);
        if masked > 0 {
            return Ok(true);
        }

        // Último recurso: remove mensagens intermediárias antigas preservando sistema e cauda.
        if messages.len() > 4 {
            let sys_count = messages
                .iter()
                .take_while(|m| m.role == Role::System)
                .count();
            let drop_until = (messages.len() - 2).max(sys_count);
            if drop_until > sys_count {
                messages.drain(sys_count..drop_until);
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn sleep_with_cancel(&self, delay: Duration) -> bool {
        if delay.is_zero() {
            return !self.cancellation.is_cancelled();
        }
        tokio::select! {
            biased;
            _ = self.cancellation.cancelled() => false,
            _ = tokio::time::sleep(delay) => true,
        }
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

    async fn execute_tool_call(&self, call: &ToolCall, blocked: bool) -> Result<ToolCallResult, AgentError> {
        self.session
            .emit(SessionEvent::ToolCall { call: call.clone() })
            .await?;

        let execution = if blocked {
            Ok(ToolCallResult::failure(
                call.id.clone(),
                vec![ContentBlock::text(
                    "Chamada repetida bloqueada pelo harness. Use os resultados anteriores ou tente outra abordagem.",
                )],
            ))
        } else {
            self.resolve_tool(call).await
        };
        let result = match execution {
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
            .append(ChatMessage::tool_result(result.clone()))
            .await?;
        Ok(result)
    }

    /// Resolves and executes one tool call, returning its structured result.
    async fn resolve_tool(&self, call: &ToolCall) -> Result<ToolCallResult, AgentError> {
        let Some(tool) = self.tools.get(&call.name) else {
            let available: Vec<String> = self
                .tools
                .schemas()
                .into_iter()
                .map(|schema| schema.name)
                .collect();
            let suggestion = suggest_tool_name(&call.name, &available)
                .map(|name| format!(" Você quis dizer \"{name}\"?"))
                .unwrap_or_default();
            return Ok(ToolCallResult::failure(
                call.id.clone(),
                vec![ContentBlock::text(format!(
                    "ferramenta desconhecida: {}.{}",
                    call.name, suggestion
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
                if matches!(call.name.as_str(), "bash" | "run_command") {
                    result.is_error = output.metadata.get("data")
                        .and_then(|data| data.get("exitCode"))
                        .and_then(Value::as_i64)
                        .is_some_and(|code| code != 0);
                }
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
            ApprovalPolicy::Dynamic(mode) => {
                if tool_auto_approved_in_mode(read_approval_mode(mode), tool_name) {
                    return Ok(ApprovalDecision::Approved);
                }
                self.approval_resolver.clone()
            }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderFailureClass {
    Transient,
    ContextOverflow,
    Fatal,
}

fn is_observation_tool(name: &str) -> bool {
    matches!(name, "run_command" | "bash" | "read_file" | "list_directory" | "search_files" | "search" | "glob" | "skill")
}

fn classify_provider_error(error: &ProviderError) -> ProviderFailureClass {
    let lower = error.to_string().to_ascii_lowercase();
    if [
        "context_length",
        "maximum context",
        "too many tokens",
        "token limit",
        "context window",
        "exceeds the limit",
        "reduce the length",
        "payload too large",
        "413",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        return ProviderFailureClass::ContextOverflow;
    }

    if [
        "429",
        "502",
        "503",
        "504",
        "529",
        "rate limit",
        "too many requests",
        "timeout",
        "timed out",
        "connection",
        "reset",
        "overloaded",
        "temporarily unavailable",
        "broken pipe",
        "unexpected eof",
        "try again",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        return ProviderFailureClass::Transient;
    }

    ProviderFailureClass::Fatal
}

fn compute_backoff(config: &RetryConfig, attempt: u32, message: &str) -> Duration {
    if let Some(retry_after) = parse_retry_after(message) {
        return retry_after.min(Duration::from_secs(30));
    }
    let factor = 1u32.checked_shl(attempt.min(10)).unwrap_or(u32::MAX);
    let base = config
        .initial_backoff
        .saturating_mul(factor)
        .min(config.max_backoff);
    // Deterministic sub-25% jitter based on current subsecond nanos to avoid thundering herd.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let jitter_ms = (nanos % 200) as u64;
    base.saturating_add(Duration::from_millis(jitter_ms))
        .min(config.max_backoff)
}

fn parse_retry_after(message: &str) -> Option<Duration> {
    let lower = message.to_ascii_lowercase();
    for marker in ["retry-after:", "retry after ", "try again in "] {
        if let Some(idx) = lower.find(marker) {
            let rest = lower[idx + marker.len()..].trim_start();
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(secs) = digits.parse::<u64>()
                && secs > 0
            {
                return Some(Duration::from_secs(secs));
            }
        }
    }
    None
}

/// Deterministic JetBrains-style observation masking: keeps the most recent
/// `keep_recent` tool outputs verbatim and replaces older ones with a compact
/// marker so the conversation structure and tool_call/tool_result pairing stay valid.
fn mask_old_observations_in_place(messages: &mut [ChatMessage], keep_recent: usize) -> usize {
    let mut tool_positions: Vec<(usize, usize)> = Vec::new();
    for (msg_idx, msg) in messages.iter().enumerate() {
        for (block_idx, block) in msg.content.iter().enumerate() {
            if matches!(block, ContentBlock::ToolResult { .. }) {
                tool_positions.push((msg_idx, block_idx));
            }
        }
    }
    let protect = keep_recent.min(tool_positions.len());
    let mask_count = tool_positions.len().saturating_sub(protect);
    let mut masked = 0usize;

    for &(msg_idx, block_idx) in &tool_positions[..mask_count] {
        if let Some(ContentBlock::ToolResult { result }) =
            messages[msg_idx].content.get_mut(block_idx)
        {
            let chars = result.text().chars().count();
            if chars > 160 {
                let status = if result.is_error { "erro" } else { "ok" };
                result.content = vec![ContentBlock::text(format!(
                    "[Observação anterior omitida para economizar contexto (call_id: {}, ~{} chars, status: {}). Releia o arquivo/busca se necessário.]",
                    result.call_id, chars, status
                ))];
                masked += 1;
            }
        }
    }
    masked
}

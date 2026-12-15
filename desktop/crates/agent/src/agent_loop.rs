//! The agent loop: LLM → tool calls → results → LLM, until a final answer.

use std::collections::{HashMap, HashSet};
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
    #[error("Resposta truncada pelo provedor ({reason})")]
    OutputLimit { reason: String, partial: String },
    #[error("Resposta interrompida após saída parcial: {0}")]
    PartialStream(String),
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
    /// Current session goal objective, when one is set. Injected as an
    /// ephemeral system message on every request so the model keeps
    /// working toward it across turns without polluting the history.
    pub goal: Option<String>,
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
            goal: None,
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
    active_goal: Option<Arc<dyn Fn() -> Option<String> + Send + Sync>>,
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
            active_goal: None,
        }
    }

    /// Read the current planner state at each round, including goals created mid-turn.
    pub fn with_active_goal(
        mut self,
        active_goal: impl Fn() -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.active_goal = Some(Arc::new(active_goal));
        self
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
        let cycle_budget = self.config.max_iterations.max(1);
        let mut max_iterations = cycle_budget;
        let mut iteration = 0;
        let mut cycle_progress = false;
        let mut requested_goal_update = false;
        let mut tool_attempts = HashMap::new();
        let mut blocked_rounds = 0;
        let mut needs_action = false;
        let mut truncations = 0;
        let mut partial_answer = String::new();
        let mut open_todos = HashSet::new();
        let mut stalled_rounds = 0;
        let mut executed_calls: Vec<HashSet<String>> = Vec::new();
        let mut looping_rounds = 0usize;

        let mut recovering = false;
        let mut forced_text_rounds = 0usize;
        // O registry não muda durante um run: ordenar/clonar os schemas a
        // cada rodada era trabalho repetido e tornava o conjunto visível ao
        // modelo instável entre iterações.
        let tool_schemas = {
            let mut schemas = self.tools.schemas();
            schemas.sort_by(|left, right| left.name.cmp(&right.name));
            schemas
        };
        while iteration < max_iterations {
            iteration += 1;
            let live_goal = self.active_goal.as_ref().and_then(|read| read());
            let goal = live_goal
                .as_deref()
                .or(self.config.goal.as_deref())
                .map(str::trim)
                .filter(|goal| !goal.is_empty());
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

            // Sinks compartilham o `Arc` internamente; aqui materializamos a
            // cópia mutável da rodada (prefixos efêmeros entram no request).
            let mut history: Vec<ChatMessage> =
                self.session.history().await?.iter().cloned().collect();
            let history_len = history.len();
            if truncations > 0 {
                if !partial_answer.is_empty() {
                    history.push(ChatMessage::assistant(partial_answer.clone()));
                }
                history.push(ChatMessage::system(
                    "A resposta anterior atingiu o limite de saída. Continue de forma concisa a partir do trecho recebido. Nenhuma ferramenta daquela resposta foi executada. Reenvie chamadas necessárias por inteiro.",
                ));
            }
            if needs_action {
                history.push(ChatMessage::system(
                    "Respeite o escopo do pedido. Se a ação anunciada foi solicitada, execute-a com a próxima ferramenta. Atualize as tarefas deste turno com o resultado real. Se alguma depender do usuário, marque-a como bloqueada e explique o motivo.",
                ));
            }
            if recovering || looping_rounds >= 4 {
                history.push(ChatMessage::system(RECOVERY_PROMPT));
            } else if stalled_rounds >= 2 || blocked_rounds > 0 {
                history.push(ChatMessage::system(
                    "As últimas tentativas ficaram sem progresso. Confira o erro e as ferramentas disponíveis. Retome o objetivo a partir do último resultado confirmado e execute uma ação diferente que resolva a causa ou avance outra etapa independente.",
                ));
            } else if looping_rounds >= 2 {
                history.push(ChatMessage::system(
                    "As últimas chamadas repetem quase a mesma consulta. Identifique o que já sabe e qual fato ainda falta para avançar. Busque esse fato em outra fonte ou inspecione a estrutura dos dados antes de consultar campos. Se já tem a resposta, execute a próxima etapa do objetivo.",
                ));
            }
            if self.config.plan_mode {
                history.push(ChatMessage::system(
                    "Plan mode: investigate with read-only actions and propose a concrete implementation plan. Do not modify files or other state.",
                ));
            }
            if let Some(goal) = goal {
                if iteration > cycle_budget && (iteration - 1) % cycle_budget == 0 {
                    history.push(ChatMessage::system(
                        "O orçamento de rodadas foi renovado. Antes de repetir uma investigação, confira o plano e os últimos resultados. Registre o progresso, as verificações e a próxima ação no plano e retome pela primeira etapa elegível.",
                    ));
                }
                history.push(ChatMessage::system(format!(
                    "Objetivo atual da sessão: {goal}. Trabalhe para concluí-lo ao longo da sessão.\nUse progress com target=goal apenas para consultar a meta. Atualize o plano e os critérios com evidências. Ao terminar ou encontrar um bloqueio que exige intervenção, registre o estado da meta antes de responder. Considere os resultados mais recentes das ferramentas ao avaliar os critérios, continue pelas etapas viáveis quando uma abordagem falhar e só considere o objetivo cumprido com evidência verificável."
                )));
            }
            let tools = tool_schemas.clone();
            let has_tools = !tools.is_empty();
            let request = ChatRequest {
                model: self.config.model.clone(),
                messages: history,
                tools,
            };

            let reply = match self.stream_with_retry(request, history_len).await {
                Err(AgentError::OutputLimit { partial, .. }) if truncations < 2 => {
                    partial_answer.push_str(&partial);
                    truncations += 1;
                    continue;
                }
                result => result?,
            };
            truncations = 0;
            let Some((text, tool_calls)) = reply else {
                self.emit_finished(FinishReason::Cancelled).await?;
                return Ok(RunOutcome {
                    reason: FinishReason::Cancelled,
                    iterations: iteration,
                    final_message: None,
                });
            };

            partial_answer.push_str(&text);
            let text = std::mem::take(&mut partial_answer);
            let mut content = Vec::new();
            if !text.is_empty() {
                content.push(ContentBlock::text(text.clone()));
            }
            for call in &tool_calls {
                content.push(ContentBlock::ToolCall { call: call.clone() });
            }
            let assistant = ChatMessage::new(Role::Assistant, content);
            self.session.append(assistant.clone()).await?;

            if !tool_calls.is_empty() {
                forced_text_rounds = 0;
            }
            if tool_calls.is_empty()
                && !self.config.plan_mode
                && (!open_todos.is_empty() || (has_tools && announces_action(&text)))
            {
                // Respostas só-texto forçadas não passam pelos contadores de
                // stall/blocked; sem este limite elas queimariam o orçamento
                // inteiro de rodadas repetindo o mesmo anúncio.
                forced_text_rounds += 1;
                if forced_text_rounds > 2 {
                    return self
                        .finish_with_conclusion(
                            FinishReason::ToolLoop,
                            "Turno interrompido pelo harness após respostas repetidas sem nenhuma ferramenta. A tarefa ficou incompleta.",
                            iteration,
                        )
                        .await;
                }
                needs_action = true;
                continue;
            }
            needs_action = false;
            if tool_calls.is_empty()
                && live_goal.is_some()
                && has_tools
                && !self.config.plan_mode
                && !requested_goal_update
                && iteration < max_iterations
            {
                requested_goal_update = true;
                needs_action = true;
                continue;
            }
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
            let mut round_has_similar = false;
            let mut round_has_novel = false;
            let mut round_had_mutation = false;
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
                let key = match (
                    call.name.as_str(),
                    arguments.get("command").and_then(Value::as_str),
                ) {
                    ("bash" | "run_command", Some(command)) => (
                        "run_command",
                        serde_json::json!([
                            command.trim(),
                            arguments
                                .get("workdir")
                                .and_then(Value::as_str)
                                .unwrap_or(".")
                        ])
                        .to_string(),
                    ),
                    _ => (call.name.as_str(), arguments.to_string()),
                };
                let signature = (key.0.to_owned(), key.1);
                let attempts = tool_attempts.entry(signature.clone()).or_insert(0);
                let repeated_in_round = !round_calls.insert(signature.clone());
                // Waiting again on the same running child is part of the tool contract.
                let blocked = repeated_in_round || (*attempts >= 2 && call.name != "subagent_wait");
                let mut executed_tokens: Option<HashSet<String>> = None;
                if !blocked {
                    *attempts += 1;
                    all_blocked = false;
                    // Near-duplicate detection: a call whose command/arguments
                    // closely resemble an earlier executed call (even though
                    // the exact signature differs) marks a semantic loop.
                    let tokens = command_tokens(&signature.1);
                    if executed_calls
                        .iter()
                        .any(|previous| jaccard(previous, &tokens) >= LOOP_SIMILARITY_THRESHOLD)
                    {
                        round_has_similar = true;
                    } else {
                        round_has_novel |= call.name != "subagent_wait";
                    }
                    executed_tokens = Some(tokens.clone());
                    executed_calls.push(tokens);
                }
                let result = self.execute_tool_call(&call, blocked).await?;
                if result.is_error {
                    continue;
                }
                made_progress = true;
                if matches!(call.name.as_str(), "create_todo" | "update_todo") {
                    track_todo_result(&result, &mut open_todos);
                }
                if key.0 == "run_command"
                    || matches!(
                        key.0,
                        "write_file"
                            | "edit_file"
                            | "move_file"
                            | "delete_file"
                            | "create_directory"
                    )
                {
                    // A successful mutation can invalidate previous reads and checks.
                    tool_attempts
                        .retain(|entry, _| entry == &signature || !is_observation_tool(&entry.0));
                    // Only file mutations reset loop detection: after an
                    // edit, re-checking similar reads is legitimate. A
                    // successful shell command may just be another probe.
                    if matches!(
                        key.0,
                        "write_file"
                            | "edit_file"
                            | "move_file"
                            | "delete_file"
                            | "create_directory"
                    ) {
                        if let Some(current) = &executed_tokens {
                            executed_calls.clear();
                            executed_calls.push(current.clone());
                        }
                        round_had_mutation = true;
                    }
                }
            }
            blocked_rounds = if all_blocked { blocked_rounds + 1 } else { 0 };
            stalled_rounds = if made_progress { 0 } else { stalled_rounds + 1 };
            looping_rounds = if round_had_mutation || !round_has_similar || round_has_novel {
                0
            } else {
                looping_rounds + 1
            };
            let limit_reached = blocked_rounds >= 2 || stalled_rounds >= 4;
            if limit_reached && goal.is_some() && !recovering && iteration < max_iterations {
                // Uma rodada com ferramentas, mantendo os bloqueios e o orçamento do turno.
                recovering = true;
                continue;
            }
            if limit_reached || (recovering && !made_progress) {
                return self
                    .finish_with_conclusion(
                        FinishReason::ToolLoop,
                        "Turno interrompido pelo harness após chamadas repetidas ou falhas sem progresso. A tarefa ficou incompleta.",
                        iteration,
                    )
                    .await;
            }
            recovering = false;
            requested_goal_update = false;
            cycle_progress |= made_progress && round_has_novel;
            if iteration == max_iterations
                && !self.config.plan_mode
                && cycle_progress
                && max_iterations < cycle_budget.saturating_mul(4)
                && !self.cancellation.is_cancelled()
                && self.active_goal.as_ref().and_then(|read| read()).is_some()
            {
                // Keep the loop guards, cancellation token and persisted history across cycles.
                max_iterations = max_iterations.saturating_add(cycle_budget);
                cycle_progress = false;
            }
        }

        self.finish_with_conclusion(
            FinishReason::MaxIterations,
            "Limite de rodadas atingido. O harness interrompeu a tarefa antes da conclusão.",
            max_iterations,
        )
        .await
    }

    async fn stream_with_retry(
        &self,
        mut request: ChatRequest,
        history_len: usize,
    ) -> Result<Option<(String, Vec<ToolCall>)>, AgentError> {
        let mut transient_attempts: u32 = 0;
        let mut empty_attempts: u32 = 0;
        let mut overflow_attempts: u32 = 0;

        loop {
            match self.consume_stream(request.clone()).await {
                Ok(None) => return Ok(None),
                Ok(Some((text, tool_calls))) => {
                    if text.trim().is_empty() && tool_calls.is_empty() {
                        if empty_attempts >= self.config.retry.max_empty_retries {
                            return Err(ProviderError::Stream(
                                "O provedor encerrou a resposta sem texto ou ferramentas.".into(),
                            )
                            .into());
                        }
                        empty_attempts += 1;
                        if !self
                            .sleep_with_cancel(self.config.retry.initial_backoff)
                            .await
                        {
                            return Ok(None);
                        }
                        continue;
                    }
                    return Ok(Some((text, tool_calls)));
                }
                Err(AgentError::Provider(error)) => match classify_provider_error(&error) {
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
                        if overflow_attempts < self.config.retry.max_context_overflow_retries =>
                    {
                        overflow_attempts += 1;
                        let recovered = self
                            .recover_context_overflow(
                                &mut request.messages,
                                overflow_attempts,
                                history_len,
                            )
                            .await?;
                        if !recovered {
                            return Err(AgentError::Provider(error));
                        }
                    }
                    _ => return Err(AgentError::Provider(error)),
                },
                Err(other) => return Err(other),
            }
        }
    }

    async fn recover_context_overflow(
        &self,
        messages: &mut Vec<ChatMessage>,
        attempt: u32,
        history_len: usize,
    ) -> Result<bool, AgentError> {
        if attempt == 1
            && let Some(compactor) = &self.compactor
            && let Ok(outcome) = compactor
                .compact(
                    self.session.as_ref(),
                    messages[..history_len].to_vec(),
                    Some(&self.provider),
                )
                .await
            && outcome.compacted
        {
            let mut compacted: Vec<ChatMessage> =
                self.session.history().await?.iter().cloned().collect();
            compacted.extend(messages.drain(history_len..));
            *messages = compacted;
            return Ok(true);
        }

        // Fallback determinístico (JetBrains Observation Masking): mascara resultados
        // de ferramentas antigos mantendo os mais recentes para caber na janela.
        let keep_recent = if attempt <= 1 { 2 } else { 0 };
        let masked = mask_old_observations_in_place(messages, keep_recent);
        if masked > 0 {
            return Ok(true);
        }

        // Preserve o pedido, as instruções e a última troca completa com as ferramentas.
        let user = messages.iter().rposition(|m| m.role == Role::User);
        let assistant = messages.iter().rposition(|m| m.role == Role::Assistant);
        let tail = assistant
            .filter(|&i| user.is_none_or(|u| i > u))
            .unwrap_or(messages.len());
        let before = messages.len();
        let mut index = 0;
        messages.retain(|message| {
            let keep = message.role == Role::System || Some(index) == user || index >= tail;
            index += 1;
            keep
        });
        Ok(messages.len() < before)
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
        let mut stream = tokio::select! {
            biased;
            _ = self.cancellation.cancelled() => return Ok(None),
            stream = self.provider.stream(request) => stream?,
        };
        let mut text = String::new();
        let mut tool_calls = Vec::new();

        loop {
            let next = tokio::select! {
                biased;
                _ = self.cancellation.cancelled() => return Ok(None),
                event = stream.next() => event,
            };

            let event = next.unwrap_or_else(|| {
                Err(ProviderError::Stream(
                    "unexpected EOF antes do evento terminal".into(),
                ))
            });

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
                Err(ProviderError::OutputLimit(reason)) => {
                    return Err(AgentError::OutputLimit {
                        reason,
                        partial: text,
                    });
                }
                Err(error) if !text.is_empty() || !tool_calls.is_empty() => {
                    return Err(AgentError::PartialStream(error.to_string()));
                }
                Err(error) => return Err(AgentError::Provider(error)),
            }
        }

        Ok(Some((text, tool_calls)))
    }

    async fn execute_tool_call(
        &self,
        call: &ToolCall,
        blocked: bool,
    ) -> Result<ToolCallResult, AgentError> {
        self.session
            .emit(SessionEvent::ToolCall { call: call.clone() })
            .await?;

        let execution = if blocked {
            Ok(ToolCallResult::failure(
                call.id.clone(),
                vec![ContentBlock::text(
                    "Chamada repetida bloqueada pelo harness. Reaproveite o resultado anterior e avance por outro caminho dentro do escopo autorizado.",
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
        // Argumento inválido não encerra o run: vira falha visível para o
        // modelo corrigir na próxima rodada.
        let arguments = match self.parse_arguments(call, &schema) {
            Ok(arguments) => arguments,
            Err(error) => {
                return Ok(ToolCallResult::failure(
                    call.id.clone(),
                    vec![ContentBlock::text(format!(
                        "argumentos inválidos para \"{}\": {error}. Reenvie a chamada com argumentos conforme o schema da ferramenta.",
                        call.name
                    ))],
                ));
            }
        };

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
                    result.is_error = output.metadata.get("data").is_some_and(|data| {
                        data.get("exitCode")
                            .and_then(Value::as_i64)
                            .is_some_and(|code| code != 0)
                            || data.get("signal").is_some_and(|signal| !signal.is_null())
                            || data.get("timedOut").and_then(Value::as_bool) == Some(true)
                    });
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

    /// Ends the run with a model-written conclusion whenever possible.
    ///
    /// Instead of cutting the turn with a harness sentence, one final
    /// tool-less round asks the model to report, from the evidence already
    /// gathered, what was done, what was verified and what remains pending
    /// or blocked. The harness `fallback` text is only used when that round
    /// yields no text (provider failure, empty reply, cancellation).
    async fn finish_with_conclusion(
        &self,
        reason: FinishReason,
        fallback: &str,
        iterations: usize,
    ) -> Result<RunOutcome, AgentError> {
        let concluded = self.conclusion_round().await;
        if concluded.is_none() && self.cancellation.is_cancelled() {
            self.emit_finished(FinishReason::Cancelled).await?;
            return Ok(RunOutcome {
                reason: FinishReason::Cancelled,
                iterations,
                final_message: None,
            });
        }
        let (message, streamed) = match concluded {
            Some(text) if !text.trim().is_empty() => (ChatMessage::assistant(text), true),
            _ => (ChatMessage::assistant(fallback), false),
        };
        self.session.append(message.clone()).await?;
        if !streamed {
            self.session
                .emit(SessionEvent::TextDelta {
                    text: fallback.to_owned(),
                })
                .await?;
        }
        self.emit_finished(reason).await?;
        Ok(RunOutcome {
            reason,
            iterations,
            final_message: Some(message),
        })
    }

    /// One tool-less provider round asking for the final report. Best
    /// effort: provider errors degrade to `None` so the caller can fall
    /// back to the harness text.
    async fn conclusion_round(&self) -> Option<String> {
        if self.cancellation.is_cancelled() {
            return None;
        }
        let mut history: Vec<ChatMessage> = self
            .session
            .history()
            .await
            .ok()?
            .iter()
            .cloned()
            .collect();
        let history_len = history.len();
        history.push(ChatMessage::system(CONCLUSION_PROMPT));
        let request = ChatRequest {
            model: self.config.model.clone(),
            messages: history,
            tools: Vec::new(),
        };
        match self.stream_with_retry(request, history_len).await {
            Ok(Some((text, _tool_calls))) => Some(text),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderFailureClass {
    Transient,
    ContextOverflow,
    Fatal,
}

fn track_todo_result(result: &ToolCallResult, open: &mut HashSet<String>) {
    let Ok(payload) = serde_json::from_str::<Value>(&result.text()) else {
        return;
    };
    let Some(id) = payload.pointer("/todo/id").and_then(Value::as_str) else {
        return;
    };
    match payload.pointer("/todo/status").and_then(Value::as_str) {
        Some("pending" | "in_progress") => {
            open.insert(id.to_owned());
        }
        Some("done" | "cancelled" | "blocked") => {
            open.remove(id);
        }
        _ => {}
    }
}

/// Jaccard similarity at or above which two executed calls count as the
/// same probe repeated with cosmetic variations.
const LOOP_SIMILARITY_THRESHOLD: f64 = 0.75;

/// System prompt for the final tool-less round that replaces abrupt
/// termination: the model concludes from the evidence already gathered.
const CONCLUSION_PROMPT: &str = "Orçamento de rodadas encerrado pelo harness. Sem ferramentas nesta rodada: conclua com base apenas na evidência já obtida — o que foi feito, o que foi verificado (com os resultados reais) e o que ficou pendente ou bloqueado, e por quê. Não declare trabalho ou verificações que não ocorreram.";

const RECOVERY_PROMPT: &str = "Retome o objetivo agora. Separe fatos confirmados de hipóteses e descarte a estratégia que falhou. Escolha uma ação autorizada com resultado verificável e execute-a nesta rodada. Se uma etapa depender de algo indisponível, avance nas demais. Só relate um bloqueio como impedimento do objetivo se nenhuma ação viável restar. Indique a evidência e o que falta para prosseguir. Só declare sucesso após verificar o resultado.";

/// Lowercased alphanumeric tokens (length >= 2) of a call signature.
/// Quoting and punctuation are ignored, so cosmetic rewrites of the same
/// command produce near-identical token sets.
fn command_tokens(text: &str) -> HashSet<String> {
    let mut tokens = HashSet::new();
    let mut current = String::new();
    for ch in text.to_lowercase().chars() {
        if ch.is_alphanumeric() || ch == '_' {
            current.push(ch);
        } else {
            if current.len() >= 2 {
                tokens.insert(std::mem::take(&mut current));
            } else {
                current.clear();
            }
        }
    }
    if current.len() >= 2 {
        tokens.insert(current);
    }
    tokens
}

fn jaccard(left: &HashSet<String>, right: &HashSet<String>) -> f64 {
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    let intersection = left.intersection(right).count() as f64;
    let union = left.union(right).count() as f64;
    intersection / union
}

fn announces_action(text: &str) -> bool {
    let line = text.trim().to_lowercase();
    !line.contains('\n')
        && line.split_whitespace().count() <= 32
        && [
            "vou executar ",
            "vou rodar ",
            "vou verificar ",
            "vou corrigir ",
            "vou testar ",
            "i'll run ",
            "i will run ",
            "i'll check ",
            "i'll fix ",
            "i'll test ",
        ]
        .iter()
        .any(|prefix| line.starts_with(prefix))
}

fn is_observation_tool(name: &str) -> bool {
    matches!(
        name,
        "run_command"
            | "bash"
            | "read_file"
            | "list_directory"
            | "search_files"
            | "search"
            | "glob"
            | "skill"
    )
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

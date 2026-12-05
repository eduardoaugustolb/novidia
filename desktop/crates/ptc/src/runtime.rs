//! The PTC runtime service and its interpreter-backed implementation.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use novidia_tools::{ApprovalPolicy, ToolContext};

use crate::bindings::HostBindings;
use crate::evaluator::{EvalContext, eval_block};
use crate::parser::Parser;
use crate::types::{PtcError, PtcFailure, PtcFailureKind, PtcMode, PtcRequest, PtcResult};
use crate::value::{Env, Value, to_json};

/// The PTC execution service.
///
/// A program failure is reported through [`PtcResult::error`]; the `Err` case
/// is reserved for caller misuse.
#[async_trait]
pub trait PtcRuntime: Send + Sync {
    /// Runs one program against the host bindings of the request.
    async fn run(&self, request: PtcRequest) -> Result<PtcResult, PtcError>;

    /// Releases the retained environment of one state owner.
    async fn release(&self, owner: &str) -> Result<(), PtcError> {
        let _ = owner;
        Ok(())
    }
}

/// Deployment configuration of the interpreter runtime.
#[derive(Clone, Debug)]
pub struct RuntimeConfig {
    /// Workspace root every file binding is confined to.
    pub root: PathBuf,
    /// Whether scripts keep their environment between runs of one owner.
    pub script_persistence: bool,
    /// Deadline applied when the request does not carry one.
    pub default_timeout_ms: Option<u64>,
    /// Ceiling applied to every requested deadline.
    pub max_timeout_ms: Option<u64>,
    /// Approval policy of the underlying workspace tools.
    pub approval_policy: ApprovalPolicy,
}

impl RuntimeConfig {
    /// Builds a configuration for one workspace root.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            script_persistence: false,
            default_timeout_ms: Some(120_000),
            max_timeout_ms: Some(600_000),
            approval_policy: ApprovalPolicy::Always,
        }
    }

    /// Enables or disables script persistence.
    pub fn with_script_persistence(mut self, enabled: bool) -> Self {
        self.script_persistence = enabled;
        self
    }

    /// Sets the default deadline.
    pub fn with_default_timeout_ms(mut self, timeout_ms: Option<u64>) -> Self {
        self.default_timeout_ms = timeout_ms;
        self
    }

    /// Sets the deadline ceiling.
    pub fn with_max_timeout_ms(mut self, timeout_ms: Option<u64>) -> Self {
        self.max_timeout_ms = timeout_ms;
        self
    }

    /// Sets the approval policy of the underlying workspace tools.
    pub fn with_approval_policy(mut self, policy: ApprovalPolicy) -> Self {
        self.approval_policy = policy;
        self
    }
}

/// Runtime that evaluates programs with the built-in expression language.
pub struct InterpreterRuntime {
    config: RuntimeConfig,
    context: ToolContext,
    state: Mutex<HashMap<String, Env>>,
}

impl InterpreterRuntime {
    /// Builds a runtime for one workspace root.
    pub async fn new(config: RuntimeConfig) -> Result<Self, PtcError> {
        let context = ToolContext::new(&config.root)
            .await
            .map_err(|error| PtcError::Workspace(error.to_string()))?
            .with_approval_policy(config.approval_policy);
        Ok(Self {
            config,
            context,
            state: Mutex::new(HashMap::new()),
        })
    }

    /// Configuration of the runtime.
    pub fn config(&self) -> &RuntimeConfig {
        &self.config
    }

    fn resolve_timeout(&self, requested: Option<u64>) -> Option<u64> {
        let timeout = requested.or(self.config.default_timeout_ms)?;
        Some(match self.config.max_timeout_ms {
            Some(maximum) => timeout.min(maximum),
            None => timeout,
        })
    }

    fn retains_state(&self, request: &PtcRequest) -> bool {
        let owned = request.state_owner.is_some();
        match request.mode {
            PtcMode::FunctionBody => false,
            PtcMode::Repl => owned,
            PtcMode::Script => owned && self.config.script_persistence,
        }
    }

    fn take_env(&self, request: &PtcRequest, retained: bool) -> Env {
        if !retained {
            return Env::default();
        }
        let Some(owner) = request.state_owner.as_deref() else {
            return Env::default();
        };
        match self.state.lock() {
            Ok(state) => state.get(owner).cloned().unwrap_or_default(),
            Err(poisoned) => poisoned
                .into_inner()
                .get(owner)
                .cloned()
                .unwrap_or_default(),
        }
    }

    fn store_env(&self, request: &PtcRequest, retained: bool, env: Env) {
        if !retained {
            return;
        }
        let Some(owner) = request.state_owner.as_deref() else {
            return;
        };
        match self.state.lock() {
            Ok(mut state) => {
                state.insert(owner.to_owned(), env);
            }
            Err(poisoned) => {
                poisoned.into_inner().insert(owner.to_owned(), env);
            }
        }
    }

    fn discard_env(&self, request: &PtcRequest) {
        let Some(owner) = request.state_owner.as_deref() else {
            return;
        };
        match self.state.lock() {
            Ok(mut state) => {
                state.remove(owner);
            }
            Err(poisoned) => {
                poisoned.into_inner().remove(owner);
            }
        }
    }

    async fn execute(
        &self,
        mode: PtcMode,
        program: &str,
        env: &mut Env,
        context: &EvalContext,
    ) -> Result<Option<Value>, PtcFailure> {
        let mut parser = Parser::new(program)
            .map_err(|error| PtcFailure::new(PtcFailureKind::Exception, error.to_string()))?;
        match mode {
            PtcMode::FunctionBody => {
                let statements = parser.parse_program().map_err(|error| {
                    PtcFailure::new(PtcFailureKind::Exception, error.to_string())
                })?;
                let outcome = eval_block(&statements, env, context, true).await?;
                Ok(outcome.value)
            }
            PtcMode::Script => {
                let statements = parser.parse_program().map_err(|error| {
                    PtcFailure::new(PtcFailureKind::Exception, error.to_string())
                })?;
                let outcome = eval_block(&statements, env, context, false).await?;
                Ok(outcome.value)
            }
            PtcMode::Repl => {
                let mut last_value = None;
                while let Some(statement) = parser.parse_next_statement().map_err(|error| {
                    PtcFailure::new(PtcFailureKind::Exception, error.to_string())
                })? {
                    let outcome = eval_block(&[statement], env, context, false).await?;
                    if let Some(value) = outcome.value {
                        last_value = Some(value);
                    }
                }
                Ok(last_value)
            }
        }
    }
}

#[async_trait]
impl PtcRuntime for InterpreterRuntime {
    async fn run(&self, request: PtcRequest) -> Result<PtcResult, PtcError> {
        let started = Instant::now();
        if request
            .state_owner
            .as_deref()
            .is_some_and(|owner| owner.trim().is_empty())
        {
            return Err(PtcError::InvalidRequest(
                "state_owner must not be empty".to_owned(),
            ));
        }
        let timeout_ms = self.resolve_timeout(request.timeout_ms);
        let retained = self.retains_state(&request);
        let mut env = self.take_env(&request, retained);
        let host = HostBindings::new(self.context.clone(), request.file_policy, &request.bindings);
        let context = EvalContext::new(host);

        let execution = self.execute(request.mode, &request.program, &mut env, &context);
        let outcome = match timeout_ms {
            Some(timeout_ms) => {
                match tokio::time::timeout(Duration::from_millis(timeout_ms), execution).await {
                    Ok(outcome) => outcome,
                    Err(_) => {
                        self.discard_env(&request);
                        let stdout = context.take_stdout();
                        return Ok(PtcResult {
                            stdout,
                            value: None,
                            error: Some(PtcFailure::new(
                                PtcFailureKind::Timeout,
                                format!("execution timed out after {timeout_ms} ms"),
                            )),
                            duration_ms: elapsed_ms(started),
                            retained: false,
                        });
                    }
                }
            }
            None => execution.await,
        };

        let stdout = context.take_stdout();
        match outcome {
            Ok(value) => {
                let json = match value.as_ref() {
                    Some(value) => match to_json(value) {
                        Some(json) => Some(json),
                        None => {
                            return Ok(PtcResult {
                                stdout,
                                value: None,
                                error: Some(PtcFailure::new(
                                    PtcFailureKind::InvalidOutput,
                                    "the completion value cannot be represented as JSON",
                                )),
                                duration_ms: elapsed_ms(started),
                                retained,
                            });
                        }
                    },
                    None => None,
                };
                self.store_env(&request, retained, env);
                Ok(PtcResult {
                    stdout,
                    value: json,
                    error: None,
                    duration_ms: elapsed_ms(started),
                    retained,
                })
            }
            Err(failure) => {
                self.store_env(&request, retained, env);
                Ok(PtcResult {
                    stdout,
                    value: None,
                    error: Some(failure),
                    duration_ms: elapsed_ms(started),
                    retained,
                })
            }
        }
    }

    async fn release(&self, owner: &str) -> Result<(), PtcError> {
        match self.state.lock() {
            Ok(mut state) => {
                state.remove(owner);
                Ok(())
            }
            Err(poisoned) => {
                poisoned.into_inner().remove(owner);
                Ok(())
            }
        }
    }
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

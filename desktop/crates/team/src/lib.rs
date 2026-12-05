//! `novidia-team` — orquestração de equipes, subagentes, workflows,
//! agendamentos, guardas, contexto e modos de interação do NOVIDIA Harness.
//!
//! O crate é a porta de entrada reescrita (em Rust) dos pacotes `team`,
//! `subagent`, `workflow`, `schedule`, `guard`, `context` e `interaction` do
//! harness original. Ele não depende do crate `agent`: a integração acontece
//! por traits próprios ([`subagent::AgentExecutor`] e
//! [`subagent::SubagentRunner`]), implementados pelo host.
//!
//! ## Módulos
//!
//! - [`team`]: equipes de agentes com papéis, modelo e escopo de acesso,
//!   distribuição de tarefas e agregação de resultados.
//! - [`subagent`]: execução isolada de tarefas, com contexto próprio, saída
//!   estruturada, status e cancelamento.
//! - [`workflow`]: grafos de etapas com execução topológica, retentativas,
//!   ramificações condicionais e relatório de execução.
//! - [`schedule`]: execuções one-shot e recorrentes com cancelamento e
//!   histórico.
//! - [`guard`]: políticas allow/deny por ferramenta, caminho e comando.
//! - [`context`]: montagem do contexto do modelo com limite de tokens,
//!   truncamento e hooks de compactação.
//! - [`interaction`]: modos de interação (automático, perguntar, delegar,
//!   somente leitura) e o fluxo de aprovação assíncrono.

pub mod cancel;
pub mod context;
pub mod error;
pub mod guard;
pub mod interaction;
pub mod schedule;
pub mod subagent;
pub mod team;
pub mod workflow;

pub use cancel::CancelToken;
pub use context::{
    CompactionHook, CompiledContext, ContextBuilder, ContextItem, ContextItemKind,
    HeuristicTokenCounter, Skill, TokenCounter,
};
pub use error::TeamError;
pub use guard::{Guard, GuardDecision, GuardPolicy, PolicyEffect, ToolInvocation, glob_match};
pub use interaction::{
    ApprovalOutcome, ApprovalRequest, Approver, CallbackApprover, InteractionDecision,
    InteractionMode, InteractionOutcome, InteractionPolicy,
};
pub use schedule::{
    Schedule, ScheduleHistoryEntry, ScheduleId, ScheduleJob, ScheduleRule, ScheduleRunStatus,
    Scheduler, cron_next_occurrence,
};
pub use subagent::{
    AgentExecutor, AgentId, AgentOutput, AgentRequest, Subagent, SubagentOutput, SubagentRegistry,
    SubagentRequest, SubagentResult, SubagentRunner, SubagentSpec, SubagentStatus,
    validate_against_schema,
};
pub use team::{
    AccessScope, AgentSpec, AgentTaskResult, TaskAssignment, TaskRequest, TaskStatus, Team,
    TeamReport, TeamTask,
};
pub use workflow::{
    BranchCase, Condition, StepKind, StepOutput, StepReport, StepStatus, Workflow, WorkflowContext,
    WorkflowExecutor, WorkflowReport, WorkflowStatus, WorkflowStep,
};

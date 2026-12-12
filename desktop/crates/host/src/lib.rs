//! `novidia-host`: servidor local do harness NOVIDIA.
//!
//! O host expõe as sessões do harness para a UI nativa via HTTP + SSE, em
//! `127.0.0.1`, com porta efêmera por padrão. A credencial é aleatória por
//! processo e vive apenas em memória; toda rota interna exige o header de
//! credencial.
//!
//! As integrações (sessões, agent loop, modelos e aprovações) são traits
//! locais ([`SessionProvider`], [`AgentLauncher`], [`ModelProvider`] e
//! [`ApprovalProvider`]), com implementações default em memória. Os crates
//! `novidia-session`, `novidia-agent` e `novidia-llm` ainda não expõem APIs,
//! então a integração definitiva fica a cargo de quem os construir.
//!
//! Além das rotas de sessão, o host expõe o workspace de arquivos
//! (`/workspace/files`, `/workspace/file`, `/workspace/search`), o terminal
//! (`/terminals` e `/terminals/{id}/...`) e as settings (`/settings`). O
//! workspace é confinado à raiz configurada em [`HostConfig::workspace_root`]
//! e as settings são persistidas em `<home>/settings.json`.
//!
//! As capacidades do harness são expostas por `/skills`, `/mcp/servers` e
//! `/tools`, alimentadas pelos providers de [`HostCapabilities`].
//!
//! O estado do planner (goals, plano e todos) é exposto por `/planner/state`,
//! alimentado pelo [`PlannerProvider`] configurado nas capabilities.
//!
//! O gateway remoto do protocolo tipado é exposto por `/remote/call` e
//! `/remote/events`, alimentado pelos providers de [`RemoteGateway`]
//! ([`RemoteServiceRegistry`] e [`RemoteEventProvider`]).

mod capabilities;
mod error;
mod model;
mod planner;
mod provider;
mod remote;
mod server;
mod settings;
mod terminal;
mod workspace;

pub use capabilities::{
    HostCapabilities, InMemoryMcpProvider, InMemorySkillProvider, InMemoryToolCatalogProvider,
    McpProvider, McpServerInfo, McpServersResponse, McpStatus, McpTransport, SkillInfo,
    SkillProvider, SkillsResponse, ToolCatalogProvider, ToolInfo, ToolsResponse,
};
pub use error::{ApiError, HostError};
pub use model::{
    AnswerQuestionRequest, ApprovalDecisionInput, ApprovalMode, ApprovalModeResponse,
    ApprovalOutcome, ApproveToolRequest, AttachmentEncoding, AttachmentInput, BtwRequest,
    BtwResponse, ContinueSessionRequest, ContinueSessionResponse, CreateScheduleInput,
    CreateSessionRequest, DeliverableItem, DeliverablesResponse, FileDiffEntry,
    HOST_PROTOCOL_VERSION, HealthResponse, HostEvent, HostIdentity, Message, MessageBlock,
    ModelInfo, ModelsResponse, PendingApproval, PendingApprovalsResponse, PendingQuestion,
    PendingQuestionsResponse, QuestionAnswer, QuestionSummary, ScheduleItem, ScheduleRule,
    ScheduleRuleKind, ScheduleStatus, SchedulesResponse, SendMessageRequest, SendMessageResponse,
    SessionDetail, SessionDiffsResponse, SessionEvent, SessionState, SessionSummary,
    SetApprovalModeRequest, ToggleScheduleInput, ToolSummary, UpdateSessionRequest, UserMessage,
    compute_diff_stats, format_tool_natural_summary,
};
pub use planner::{
    InMemoryPlannerProvider, PlannerGoal, PlannerGoalMetric, PlannerPlan, PlannerPlanStep,
    PlannerPriority, PlannerProvider, PlannerStateResponse, PlannerStatus, PlannerTodo,
};
pub use provider::{
    AgentLauncher, ApprovalProvider, DeliverableProvider, EventPublisher, EventStream,
    HostDependencies, InMemoryAgent, InMemoryApprovals, InMemoryDeliverables, InMemoryModels,
    InMemoryRtkMetricsProvider, InMemorySchedules, InMemorySessionProvider, ModelProvider,
    QuestionProvider, RtkMetricsProvider, ScheduleProvider, SessionProvider,
};
pub use remote::{
    EmptyRemoteEventProvider, EmptyRemoteServiceRegistry, RemoteEventProvider, RemoteEventStream,
    RemoteGateway, RemoteServiceRegistry,
};
pub use server::{
    CREDENTIAL_HEADER, Host, HostConfig, HostState, LEGACY_CREDENTIAL_HEADER, RemoteEventsQuery,
    TerminalInputRequest, TerminalOutputQuery, TerminalResizeRequest, WorkspaceFileQuery,
    WorkspaceFilesQuery, WorkspaceSearchQuery,
};
pub use settings::{SETTINGS_FILE_NAME, SettingsStore};
pub use terminal::{
    CreateTerminalRequest, OutputChunk, TerminalEntry, TerminalEventCallback, TerminalInfo,
    TerminalOutputResponse, TerminalOwner, TerminalRegistry, TerminalSummary,
};
pub use workspace::{
    Workspace, WorkspaceEntry, WorkspaceFile, WorkspaceListing, WorkspaceMatch, WorkspaceSearch,
};

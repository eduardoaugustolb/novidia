use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use ivvo_agent::provider::{ChatRequest as AgentChatRequest, ProviderEvent};
use ivvo_agent::{
    AgentLoop, AgentLoopConfig, ApprovalMode, ApprovalPolicy, ChatMessage, ChatProvider,
    ContentBlock, MemorySession, Role, SessionSink, SharedApprovalMode, ToolCallResult,
    ToolRegistry, shared_approval_mode,
};
use ivvo_cordis::Registry;
use ivvo_deliverables::DeliverablesRuntime;
use ivvo_host::{
    AgentLauncher, AttachmentEncoding, AttachmentInput, BtwRequest, BtwResponse, EventPublisher,
    Host, HostCapabilities, HostConfig, HostDependencies, HostError, RtkMetricsProvider,
    SettingsStore, UserMessage,
};
use ivvo_jobs::JobRegistry;
use ivvo_llm::{AdapterConfig, LlmAdapter, NvidiaPlaygroundAdapter};
use ivvo_ptc::{InterpreterRuntime, PtcRuntime, RuntimeConfig as PtcRuntimeConfig};
use ivvo_session::{
    Message as StoreMessage, MessageBlock, MessageRole, SessionState, SessionStore,
};
use ivvo_skill::SkillCatalog;
use ivvo_tools::{RtkTracker, ToolContext, ToolRegistry as WorkspaceToolRegistry};
use ivvo_workspace::{
    Attachment, AttachmentBudget, AttachmentOrigin, AttachmentStore, Workspace,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::adapters::{LlmChatProvider, ModelProviderImpl};
use crate::approvals::{
    Approvals, PendingApprovalRegistry, SessionAllowRules, SessionApprovalResolver,
};
use crate::capabilities::{McpSnapshot, host_capabilities, refresh_mcp_snapshot};
use crate::compaction::{
    ContextCompactionSink, SessionCompactionService, build_session_command_registry,
    command_context, context_budget_for_model, default_pruner, session_compactor,
};
use crate::deliverables::RuntimeDeliverablesProvider;
use crate::harness_features::{DiffRecorder, HooksConfig, install_harness_middleware};
use crate::mcp::McpRuntime;
use crate::planner::PlannerRuntime;
use crate::plugins::{PluginResolverImpl, default_entries};
use crate::questions::{QuestionBus, Questions, SessionQuestionSink};
use crate::remote::{RuntimeRemoteEventProvider, remote_registry};
use crate::schedule::{
    RuntimeScheduleProvider, ScheduleDeliveryTarget, ScheduleRuntime, append_scheduled_message,
};
use crate::session::{CancellationRegistry, StoreSessionProvider, StoreSessionSink};
use crate::toolbridge::{build_session_tools, build_session_tools_with_mode};

/// Tools que esperam o usuário e, por isso, não recebem o orçamento padrão
/// de execução das demais chamadas.
const BLOCKING_TOOLS: &[&str] = &["ask_user", "wait", "delegate", "subagent_wait"];

/// Modelo usado para gerar títulos curtos de novas sessões.
pub const TITLE_GENERATION_MODEL: &str = "thinkingmachines/inkling-2-mini";
const TITLE_GENERATION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);
const MAX_GENERATED_TITLE_CHARS: usize = 60;
const ATTACHMENT_QUOTA_BYTES: u64 = 128 * 1024 * 1024;

async fn persist_and_render_attachments(
    workspace_root: &Path,
    attachments: &[AttachmentInput],
    publisher: &dyn EventPublisher,
    session_id: &str,
) -> Option<String> {
    if attachments.is_empty() {
        return None;
    }
    let Ok(workspace) = Workspace::create(workspace_root) else {
        tracing::warn!("não foi possível abrir o workspace para salvar anexos");
        return None;
    };
    let store = AttachmentStore::new(workspace.clone());
    let mut stored: Vec<Attachment> = Vec::with_capacity(attachments.len());

    for item in attachments {
        let saved = if let Some(content) = &item.content {
            let bytes = match item.encoding {
                AttachmentEncoding::Utf8 => content.as_bytes().to_vec(),
                AttachmentEncoding::Base64 => match decode_base64(content) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        tracing::warn!(name = %item.name, %error, "anexo base64 inválido ignorado");
                        continue;
                    }
                },
            };
            store
                .save(&item.name, &bytes, AttachmentOrigin::Upload)
                .await
        } else if let Some(rel_path) = &item.path {
            match workspace
                .fs()
                .read_bytes(Path::new(rel_path), 16 * 1024 * 1024)
                .await
            {
                Ok(bytes) => {
                    let name = if item.name.trim().is_empty() {
                        rel_path.as_str()
                    } else {
                        item.name.as_str()
                    };
                    store
                        .save(
                            name,
                            &bytes,
                            AttachmentOrigin::External {
                                path: rel_path.clone(),
                            },
                        )
                        .await
                }
                Err(error) => {
                    tracing::warn!(path = %rel_path, %error, "não foi possível ler o anexo do workspace");
                    continue;
                }
            }
        } else {
            continue;
        };

        match saved {
            Ok(attachment) => stored.push(attachment),
            Err(error) => {
                tracing::warn!(name = %item.name, %error, "falha ao salvar anexo");
            }
        }
    }

    if stored.is_empty() {
        return None;
    }

    if let Err(error) = store
        .prune_oldest_if_over_quota(ATTACHMENT_QUOTA_BYTES)
        .await
    {
        tracing::warn!(%error, "falha ao aplicar cota de anexos");
    }

    let summary_json: Vec<_> = stored
        .iter()
        .map(|att| {
            serde_json::json!({
                "id": att.id,
                "name": att.name,
                "mime": att.mime,
                "size": att.size,
                "storedPath": att.stored_path,
            })
        })
        .collect();
    let _ = publisher
        .publish(
            session_id,
            "attachments.stored",
            serde_json::json!({ "attachments": summary_json }),
        )
        .await;

    match store
        .render_for_context(&stored, &AttachmentBudget::default())
        .await
    {
        Ok(rendered) if !rendered.trim().is_empty() => Some(rendered),
        Ok(_) => None,
        Err(error) => {
            tracing::warn!(%error, "falha ao renderizar anexos para o contexto");
            None
        }
    }
}

fn decode_base64(input: &str) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            break;
        }
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("caractere base64 inválido"),
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

fn sanitize_generated_title(raw: &str) -> Option<String> {
    let line = raw.lines().map(str::trim).find(|line| !line.is_empty())?;
    let stripped = line
        .trim_matches(|ch: char| ch == '"' || ch == '\'' || ch == '`' || ch == '*')
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if stripped.is_empty() {
        return None;
    }
    let truncated: String = stripped.chars().take(MAX_GENERATED_TITLE_CHARS).collect();
    Some(truncated.trim().to_owned())
}

fn spawn_session_title_generation(
    store: SessionStore,
    provider: Arc<dyn ChatProvider>,
    publisher: Arc<dyn EventPublisher>,
    session_id: String,
    user_prompt: String,
) {
    let prompt = user_prompt.trim().to_owned();
    if prompt.is_empty() || prompt.starts_with('/') {
        return;
    }
    tokio::spawn(async move {
        let Ok(session) = store.open_session(&session_id).await else {
            return;
        };
        let is_default_title = session
            .title
            .as_deref()
            .map(str::trim)
            .is_none_or(|title| title.is_empty() || title == "Nova sessão");
        if !is_default_title || session.messages.len() > 1 {
            return;
        }

        let request = AgentChatRequest {
            model: Some(TITLE_GENERATION_MODEL.to_owned()),
            messages: vec![
                ChatMessage::system(
                    "Gere um título curto e descritivo (máximo 6 palavras, sem aspas nem pontuação final) para o chat a partir da primeira mensagem do usuário, no mesmo idioma da mensagem.",
                ),
                ChatMessage::user(prompt),
            ],
            tools: Vec::new(),
        };

        let generated = tokio::time::timeout(TITLE_GENERATION_TIMEOUT, async {
            let mut stream = provider.stream(request).await.ok()?;
            let mut text = String::new();
            while let Some(item) = stream.next().await {
                match item {
                    Ok(ProviderEvent::TextDelta { text: delta }) => text.push_str(&delta),
                    Ok(ProviderEvent::Done) => break,
                    Err(_) => return None,
                    _ => {}
                }
            }
            sanitize_generated_title(&text)
        })
        .await
        .ok()
        .flatten();

        if let Some(title) = generated
            && store.rename_session(&session_id, &title).await.is_ok()
        {
            let _ = publisher
                .publish(
                    &session_id,
                    "session.renamed",
                    serde_json::json!({ "title": title }),
                )
                .await;
        }
    });
}

#[derive(Debug, Error)]
pub enum HarnessError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("session store error: {0}")]
    Session(#[from] ivvo_session::SessionError),
    #[error("llm adapter error: {0}")]
    Llm(#[from] ivvo_llm::LlmError),
    #[error("skill error: {0}")]
    Skill(#[from] ivvo_skill::SkillError),
    #[error("plugin runtime error: {0}")]
    Cordis(#[from] ivvo_cordis::CordisError),
    #[error("tool error: {0}")]
    Tool(#[from] ivvo_tools::ToolError),
    #[error("ptc error: {0}")]
    Ptc(#[from] ivvo_ptc::PtcError),
    #[error("host error: {0}")]
    Host(#[from] HostError),
    #[error("plugin setup failed: {0}")]
    PluginSetup(String),
}

#[derive(Clone, Debug)]
pub struct HarnessBuilder {
    home: PathBuf,
    profile: String,
    workspace: PathBuf,
    nvidia_base: String,
    model: String,
    port: Option<u16>,
    credential: Option<String>,
    tool_timeout: Option<std::time::Duration>,
}

impl Default for HarnessBuilder {
    fn default() -> Self {
        Self {
            home: ivvo_paths::dot_dir("."),
            profile: "default".to_owned(),
            workspace: PathBuf::from("."),
            nvidia_base: NvidiaPlaygroundAdapter::DEFAULT_BASE_URL.to_owned(),
            model: "default".to_owned(),
            port: None,
            credential: None,
            tool_timeout: None,
        }
    }
}

impl HarnessBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn home(mut self, path: impl Into<PathBuf>) -> Self {
        self.home = path.into();
        self
    }

    pub fn profile(mut self, name: impl Into<String>) -> Self {
        self.profile = name.into();
        self
    }

    pub fn workspace(mut self, path: impl Into<PathBuf>) -> Self {
        self.workspace = path.into();
        self
    }

    pub fn nvidia_base(mut self, url: impl Into<String>) -> Self {
        self.nvidia_base = url.into();
        self
    }

    pub fn model(mut self, name: impl Into<String>) -> Self {
        self.model = name.into();
        self
    }

    /// Porta fixa do host local (por padrão, porta efêmera).
    pub fn port(mut self, port: u16) -> Self {
        self.port = Some(port);
        self
    }

    /// Credencial explícita para o host local (por padrão, aleatória em memória).
    pub fn credential(mut self, token: impl Into<String>) -> Self {
        self.credential = Some(token.into());
        self
    }

    /// Timeout máximo aplicado a cada chamada de tool (padrão: 120s).
    pub fn tool_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.tool_timeout = Some(timeout);
        self
    }

    pub async fn build(self) -> Result<Harness, HarnessError> {
        std::fs::create_dir_all(&self.home)?;
        std::fs::create_dir_all(&self.workspace)?;
        let profile_home = self.home.join(&self.profile);
        std::fs::create_dir_all(&profile_home)?;

        let store = SessionStore::open(profile_home.join("sessions.db")).await?;
        let adapter: Arc<dyn LlmAdapter> = Arc::new(NvidiaPlaygroundAdapter::with_config(
            self.nvidia_base.clone(),
            None,
            AdapterConfig::default(),
        )?);

        // O modelo "default" não existe no catálogo do proxy: resolvemos o
        // primeiro modelo disponível para que a sessão tenha um alvo válido.
        let model = if self.model == "default" {
            match adapter.models().await {
                Ok(catalog) => catalog
                    .first()
                    .map(|info| info.id.clone())
                    .unwrap_or_else(|| self.model.clone()),
                Err(error) => {
                    tracing::warn!(%error, "não foi possível listar os modelos do proxy");
                    self.model.clone()
                }
            }
        } else {
            self.model.clone()
        };

        let mut workspace_tools = WorkspaceToolRegistry::new();
        ivvo_tools::register_standard_tools_with_aliases(&mut workspace_tools)?;
        let workspace_tools = Arc::new(workspace_tools);
        let tool_context = ToolContext::new(&self.workspace).await?;
        let agent_tools = ToolRegistry::new();
        let skills = crate::config_scope::skills(&self.home, &self.workspace).await?;

        let mut registry = Registry::new();
        let mut resolver = PluginResolverImpl::new(
            Arc::clone(&adapter),
            store.clone(),
            skills.clone(),
            Arc::clone(&workspace_tools),
            agent_tools.clone(),
            tool_context.clone(),
            self.profile.clone(),
        );
        let entries = default_entries(&self.profile);
        let report = registry.load_entries(&entries, &mut resolver);
        if let Some(failure) = report.failures.first() {
            return Err(HarnessError::PluginSetup(failure.to_string()));
        }

        let skills = Arc::new(skills);
        let mcp = match McpRuntime::load(&self.home, &self.workspace).await {
            Ok(runtime) => Arc::new(runtime),
            Err(error) => {
                tracing::warn!(%error, "não foi possível carregar a configuração MCP");
                Arc::new(McpRuntime::empty())
            }
        };
        let mcp_snapshot: McpSnapshot = Arc::new(Mutex::new(Vec::new()));
        refresh_mcp_snapshot(&mcp, &mcp_snapshot).await;
        let mcp_task = tokio::spawn({
            let mcp = Arc::clone(&mcp);
            let snapshot = Arc::clone(&mcp_snapshot);
            async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    refresh_mcp_snapshot(&mcp, &snapshot).await;
                }
            }
        });
        let planner = Arc::new(PlannerRuntime::load(&self.workspace));
        let mut capabilities = host_capabilities(
            Arc::clone(&skills),
            Arc::clone(&workspace_tools),
            Arc::clone(&mcp_snapshot),
            Arc::clone(&planner),
        );
        capabilities.skills = Arc::new(crate::capabilities::RuntimeSkillProvider::scoped(
            Arc::clone(&skills),
            self.home.clone(),
        ));
        capabilities.mcp = Arc::new(crate::capabilities::RuntimeMcpProvider::scoped(
            Arc::clone(&mcp_snapshot),
            self.home.clone(),
            self.workspace.clone(),
        ));

        let jobs = Arc::new(JobRegistry::new());
        let ptc = Arc::new(
            InterpreterRuntime::new(PtcRuntimeConfig::new(self.workspace.clone()))
                .await
                .map_err(HarnessError::Ptc)?,
        );
        let cancellations = CancellationRegistry::default();
        let pending = PendingApprovalRegistry::default();
        let allow_rules = SessionAllowRules::default();
        let diffs = DiffRecorder::default();
        let spill_dir = self.home.join("spill");
        let settings_store = Arc::new(SettingsStore::new(&self.home));
        let settings_state = settings_store.state().await.ok();
        let initial_mode = settings_state
            .as_ref()
            .and_then(|s| s.get("approvalMode"))
            .and_then(|v| serde_json::from_value::<ApprovalMode>(v.clone()).ok())
            .unwrap_or(ApprovalMode::Normal);
        let approval_mode = shared_approval_mode(initial_mode);
        let tool_timeout = resolve_tool_timeout(self.tool_timeout, settings_state.as_ref());

        let provider = StoreSessionProvider::new(store.clone(), cancellations.clone())
            .with_approvals(pending.clone())
            .with_diffs(diffs.clone());
        let session_provider: Arc<dyn ivvo_host::SessionProvider> = Arc::new(provider.clone());
        let remote_events = Arc::new(RuntimeRemoteEventProvider::new(provider.event_receiver()));
        let remote = remote_registry(session_provider, Arc::clone(&jobs))
            .map_err(|error| HarnessError::PluginSetup(error.to_string()))?;
        let publisher: Arc<dyn EventPublisher> = Arc::new(provider.publisher());
        let chat_provider = Arc::new(LlmChatProvider::new(Arc::clone(&adapter), model.clone()));
        let approvals = Arc::new(
            Approvals::with_mode_and_rules(
                pending.clone(),
                Arc::clone(&approval_mode),
                allow_rules.clone(),
            )
            .with_settings_store(Arc::clone(&settings_store)),
        );
        let question_bus = QuestionBus::default();
        let questions = Arc::new(Questions::new(question_bus.clone()));
        let schedule = ScheduleRuntime::new();
        let deliverables = Arc::new(DeliverablesRuntime::with_root(self.workspace.clone()));
        let rtk_enabled = settings_state
            .as_ref()
            .and_then(|s| s.get("rtkEnabled").and_then(serde_json::Value::as_bool))
            .unwrap_or(true);
        let rtk = Arc::new(RtkTracker::new(rtk_enabled));
        let launcher = Arc::new(
            RuntimeAgentLauncher::new(
                store.clone(),
                Arc::clone(&publisher),
                chat_provider,
                Arc::clone(&workspace_tools),
                self.workspace.clone(),
                Arc::clone(&jobs),
                cancellations,
                pending,
                model.clone(),
                Arc::clone(&skills),
                Arc::clone(&mcp),
                ptc,
                Arc::clone(&planner),
                question_bus.clone(),
                Arc::clone(&schedule),
                Arc::clone(&deliverables),
                Arc::clone(&rtk),
            )
            .with_approval_mode(Arc::clone(&approval_mode))
            .with_allow_rules(allow_rules)
            .with_diffs(diffs)
            .with_config_home(self.home.clone())
            .with_spill_dir(spill_dir)
            .with_tool_timeout(tool_timeout),
        );
        let schedule_target: Arc<dyn ScheduleDeliveryTarget> = launcher.clone();
        schedule.attach_target(schedule_target);
        schedule
            .start(crate::schedule::DEFAULT_SCHEDULE_TICK)
            .map_err(|error| HarnessError::PluginSetup(error.to_string()))?;
        let models = Arc::new(
            ModelProviderImpl::new(Arc::clone(&adapter)).with_default_model(model.clone()),
        );
        let dependencies = HostDependencies {
            sessions: Arc::new(provider),
            agent: launcher,
            models,
            approvals,
            publisher: Some(publisher),
            questions: Some(questions),
            schedules: Arc::new(RuntimeScheduleProvider::new(Arc::clone(&schedule))),
            deliverables: Arc::new(RuntimeDeliverablesProvider::new(Arc::clone(&deliverables))),
        };
        let remote_gateway = ivvo_host::RemoteGateway::new(remote, remote_events);

        let prototype_tools = build_session_tools(
            &workspace_tools,
            &self.workspace,
            Arc::new(crate::toolbridge::AutoApprove),
        )
        .await
        .map_err(HarnessError::PluginSetup)?;
        let prototype = AgentLoop::new(
            Arc::new(MemorySession::new()),
            Arc::new(LlmChatProvider::new(adapter, model.clone())),
            prototype_tools,
            ApprovalPolicy::Auto,
        )
        .with_config(AgentLoopConfig {
            model: Some(model.clone()),
            ..AgentLoopConfig::default()
        });

        let config = HostConfig {
            address: SocketAddr::from(([127, 0, 0, 1], self.port.unwrap_or(0))),
            credential: self.credential,
            workspace_root: self.workspace.clone(),
            home: self.home.clone(),
            ..HostConfig::default()
        };

        Ok(Harness {
            registry,
            config,
            agent_loop: Arc::new(prototype),
            dependencies,
            host: None,
            started: false,
            serve_task: None,
            shutdown_tx: None,
            base_url: None,
            credential: None,
            port: None,
            local_addr: None,
            instance_id: None,
            started_at: None,
            jobs,
            skills,
            mcp,
            planner,
            capabilities,
            remote_gateway,
            mcp_task: Some(mcp_task),
            schedule,
            deliverables,
            rtk,
        })
    }
}

pub struct Harness {
    registry: Registry,
    config: HostConfig,
    agent_loop: Arc<AgentLoop>,
    dependencies: HostDependencies,
    host: Option<Host>,
    started: bool,
    serve_task: Option<tokio::task::JoinHandle<Result<(), HostError>>>,
    shutdown_tx: Option<tokio::sync::oneshot::Sender<()>>,
    base_url: Option<String>,
    credential: Option<String>,
    port: Option<u16>,
    local_addr: Option<SocketAddr>,
    instance_id: Option<String>,
    started_at: Option<String>,
    jobs: Arc<JobRegistry>,
    skills: Arc<SkillCatalog>,
    mcp: Arc<McpRuntime>,
    planner: Arc<PlannerRuntime>,
    capabilities: HostCapabilities,
    remote_gateway: ivvo_host::RemoteGateway,
    mcp_task: Option<tokio::task::JoinHandle<()>>,
    schedule: Arc<ScheduleRuntime>,
    deliverables: Arc<DeliverablesRuntime>,
    rtk: Arc<RtkTracker>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        if let Some(task) = self.mcp_task.take() {
            task.abort();
        }
        self.schedule.shutdown();
    }
}

impl Harness {
    pub async fn start(&mut self) -> Result<(), HarnessError> {
        if self.started {
            return Ok(());
        }
        let host = Host::bind(self.config.clone(), self.dependencies.clone()).await?;
        host.set_capabilities(self.capabilities.clone());
        host.set_remote_gateway(self.remote_gateway.clone());
        host.set_rtk_metrics(Arc::new(RuntimeRtkMetricsProvider::new(Arc::clone(
            &self.rtk,
        ))));
        self.base_url = Some(host.base_url());
        self.credential = Some(host.credential().to_owned());
        self.port = Some(host.port());
        self.local_addr = Some(host.local_addr());
        self.instance_id = Some(host.instance_id().to_owned());
        self.started_at = Some(host.started_at().to_owned());
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
        self.shutdown_tx = Some(shutdown_tx);
        self.serve_task = Some(tokio::spawn(async move {
            host.serve_with_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
        }));
        self.host = None;
        self.started = true;
        Ok(())
    }

    pub fn base_url(&self) -> Option<&str> {
        self.base_url.as_deref()
    }

    pub fn credential(&self) -> Option<&str> {
        self.credential.as_deref()
    }

    pub fn port(&self) -> Option<u16> {
        self.port
    }

    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.local_addr
    }

    pub fn instance_id(&self) -> Option<&str> {
        self.instance_id.as_deref()
    }

    pub fn started_at(&self) -> Option<&str> {
        self.started_at.as_deref()
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// The registry of background jobs of the harness.
    pub fn jobs(&self) -> &JobRegistry {
        &self.jobs
    }

    /// The catalog of skills discovered in the home and in the workspace.
    pub fn skills(&self) -> &SkillCatalog {
        &self.skills
    }

    /// The MCP servers supervised by the harness.
    pub fn mcp(&self) -> &McpRuntime {
        &self.mcp
    }

    /// The planner state shared by the agent tools and the native UI.
    pub fn planner(&self) -> &PlannerRuntime {
        &self.planner
    }

    /// The scheduler shared by every session of the harness.
    pub fn schedule(&self) -> &Arc<ScheduleRuntime> {
        &self.schedule
    }

    /// The deliverables runtime shared by the `present` tool and the host.
    pub fn deliverables(&self) -> &Arc<DeliverablesRuntime> {
        &self.deliverables
    }

    /// The RTK (Rust Token Killer) toggle and efficiency tracker shared across sessions.
    pub fn rtk(&self) -> &Arc<RtkTracker> {
        &self.rtk
    }

    pub fn agent_loop(&self) -> &AgentLoop {
        &self.agent_loop
    }

    pub async fn serve(mut self) -> Result<(), HarnessError> {
        self.start().await?;
        if let Some(task) = self.serve_task.take() {
            task.await
                .map_err(|error| HarnessError::PluginSetup(error.to_string()))??;
            return Ok(());
        }
        let host = self
            .host
            .take()
            .ok_or_else(|| HarnessError::PluginSetup("host is not bound".to_owned()))?;
        host.serve().await?;
        Ok(())
    }

    pub async fn serve_with_shutdown<F>(mut self, shutdown: F) -> Result<(), HarnessError>
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        self.start().await?;
        shutdown.await;
        if let Some(sender) = self.shutdown_tx.take() {
            let _ = sender.send(());
        }
        if let Some(task) = self.serve_task.take() {
            task.await
                .map_err(|error| HarnessError::PluginSetup(error.to_string()))??;
        }
        Ok(())
    }

    pub fn write_endpoint(&self, path: impl AsRef<Path>) -> Result<EndpointFile, HarnessError> {
        let path = path.as_ref();
        let endpoint = EndpointFile {
            url: self
                .base_url()
                .ok_or_else(|| HarnessError::PluginSetup("host is not started".to_owned()))?
                .to_owned(),
            token: self
                .credential()
                .ok_or_else(|| HarnessError::PluginSetup("host is not started".to_owned()))?
                .to_owned(),
            pid: std::process::id(),
            instance_id: self
                .instance_id()
                .ok_or_else(|| HarnessError::PluginSetup("host is not started".to_owned()))?
                .to_owned(),
            protocol_version: ivvo_host::HOST_PROTOCOL_VERSION,
            started_at: self.started_at().unwrap_or_default().to_owned(),
        };
        let parent = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        ensure_private_dir(parent)?;
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("host.json");
        let temp_path = parent.join(format!(
            ".{file_name}.tmp.{}.{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let payload = serde_json::to_vec_pretty(&endpoint)?;
        write_private_file(&temp_path, &payload)?;
        if let Err(error) = std::fs::rename(&temp_path, path) {
            let _ = std::fs::remove_file(&temp_path);
            return Err(error.into());
        }
        Ok(endpoint)
    }

    /// Remove o arquivo de endpoint apenas quando ele ainda pertence a `instance_id`.
    pub fn remove_endpoint_if_owned(path: impl AsRef<Path>, instance_id: &str) -> bool {
        let path = path.as_ref();
        let Ok(raw) = std::fs::read_to_string(path) else {
            return false;
        };
        let Ok(endpoint) = serde_json::from_str::<EndpointFile>(&raw) else {
            return false;
        };
        if endpoint.instance_id == instance_id {
            std::fs::remove_file(path).is_ok()
        } else {
            false
        }
    }
}

fn default_protocol_version() -> u32 {
    ivvo_host::HOST_PROTOCOL_VERSION
}

fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EndpointFile {
    pub url: String,
    pub token: String,
    pub pid: u32,
    #[serde(default)]
    pub instance_id: String,
    #[serde(default = "default_protocol_version")]
    pub protocol_version: u32,
    #[serde(default)]
    pub started_at: String,
}

pub struct RuntimeAgentLauncher {
    store: SessionStore,
    publisher: Arc<dyn EventPublisher>,
    provider: Arc<dyn ChatProvider>,
    workspace_tools: Arc<WorkspaceToolRegistry>,
    workspace_root: PathBuf,
    jobs: Arc<JobRegistry>,
    cancellations: CancellationRegistry,
    approvals: PendingApprovalRegistry,
    model: String,
    skills: Arc<SkillCatalog>,
    mcp: Arc<McpRuntime>,
    ptc: Arc<dyn PtcRuntime>,
    planner: Arc<PlannerRuntime>,
    question_bus: QuestionBus,
    schedule: Arc<ScheduleRuntime>,
    deliverables: Arc<DeliverablesRuntime>,
    rtk: Arc<RtkTracker>,
    approval_mode: SharedApprovalMode,
    allow_rules: SessionAllowRules,
    diffs: DiffRecorder,
    hooks: Arc<HooksConfig>,
    config_home: Option<PathBuf>,
    spill_dir: PathBuf,
    tool_timeout: std::time::Duration,
    subagents: crate::subagents::SessionSubagents,
}

struct RuntimeRtkMetricsProvider {
    rtk: Arc<RtkTracker>,
}

impl RuntimeRtkMetricsProvider {
    fn new(rtk: Arc<RtkTracker>) -> Self {
        Self { rtk }
    }
}

#[async_trait::async_trait]
impl RtkMetricsProvider for RuntimeRtkMetricsProvider {
    async fn metrics(&self) -> Result<serde_json::Value, HostError> {
        serde_json::to_value(self.rtk.snapshot())
            .map_err(|error| HostError::Internal(error.to_string()))
    }

    async fn set_enabled(&self, enabled: bool) -> Result<serde_json::Value, HostError> {
        self.rtk.set_enabled(enabled);
        self.metrics().await
    }

    async fn reset(&self) -> Result<serde_json::Value, HostError> {
        self.rtk.reset();
        self.metrics().await
    }
}

impl RuntimeAgentLauncher {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        store: SessionStore,
        publisher: Arc<dyn EventPublisher>,
        provider: Arc<dyn ChatProvider>,
        workspace_tools: Arc<WorkspaceToolRegistry>,
        workspace_root: PathBuf,
        jobs: Arc<JobRegistry>,
        cancellations: CancellationRegistry,
        approvals: PendingApprovalRegistry,
        model: String,
        skills: Arc<SkillCatalog>,
        mcp: Arc<McpRuntime>,
        ptc: Arc<dyn PtcRuntime>,
        planner: Arc<PlannerRuntime>,
        question_bus: QuestionBus,
        schedule: Arc<ScheduleRuntime>,
        deliverables: Arc<DeliverablesRuntime>,
        rtk: Arc<RtkTracker>,
    ) -> Self {
        let spill_dir = ivvo_paths::dot_dir(&workspace_root).join("spill");
        Self {
            store,
            publisher,
            provider,
            workspace_tools,
            workspace_root,
            jobs,
            cancellations,
            approvals,
            model,
            skills,
            mcp,
            ptc,
            planner,
            question_bus,
            schedule,
            deliverables,
            rtk,
            approval_mode: shared_approval_mode(ApprovalMode::Normal),
            allow_rules: SessionAllowRules::default(),
            diffs: DiffRecorder::default(),
            hooks: Arc::new(HooksConfig::default()),
            config_home: None,
            spill_dir,
            tool_timeout: crate::timeout::DEFAULT_TOOL_TIMEOUT,
            subagents: Default::default(),
        }
    }

    pub fn with_approval_mode(mut self, mode: SharedApprovalMode) -> Self {
        self.approval_mode = mode;
        self
    }

    pub fn with_allow_rules(mut self, allow_rules: SessionAllowRules) -> Self {
        self.allow_rules = allow_rules;
        self
    }

    pub fn with_diffs(mut self, diffs: DiffRecorder) -> Self {
        self.diffs = diffs;
        self
    }

    pub fn with_hooks(mut self, hooks: Arc<HooksConfig>) -> Self {
        self.hooks = hooks;
        self
    }

    fn with_config_home(mut self, home: PathBuf) -> Self {
        self.config_home = Some(home);
        self
    }

    pub fn with_spill_dir(mut self, spill_dir: PathBuf) -> Self {
        self.spill_dir = spill_dir;
        self
    }

    pub fn with_tool_timeout(mut self, tool_timeout: std::time::Duration) -> Self {
        self.tool_timeout = tool_timeout;
        self
    }
    pub async fn launch_inner(
        &self,
        session_id: &str,
        message: Option<UserMessage>,
        started_message_id: String,
        model_override: Option<String>,
        plan_mode: bool,
    ) -> Result<(), HostError> {
        let store = self.store.clone();
        let publisher = Arc::clone(&self.publisher);
        let provider = Arc::clone(&self.provider);
        let workspace_tools = Arc::clone(&self.workspace_tools);
        let mut workspace_root = self.workspace_root.clone();
        if let Ok(session) = store.open_session(session_id).await
            && let Some(dir) = session.working_directory
            && dir.is_dir()
        {
            workspace_root = dir;
        }
        let jobs = Arc::clone(&self.jobs);
        let cancellations = self.cancellations.clone();
        let approvals = self.approvals.clone();
        let skills = match &self.config_home {
            Some(home) => Arc::new(
                crate::config_scope::skills(home, &workspace_root)
                    .await
                    .map_err(|error| HostError::Internal(error.to_string()))?,
            ),
            None => Arc::clone(&self.skills),
        };
        let mcp = Arc::clone(&self.mcp);
        let scoped_mcp_home = self.config_home.clone().filter(|_| {
            workspace_root.canonicalize().ok() != self.workspace_root.canonicalize().ok()
        });
        let ptc = Arc::clone(&self.ptc);
        let planner = Arc::clone(&self.planner);
        let question_bus = self.question_bus.clone();
        let schedule = Arc::clone(&self.schedule);
        let deliverables = Arc::clone(&self.deliverables);
        let rtk = Arc::clone(&self.rtk);
        let approval_mode = Arc::clone(&self.approval_mode);
        let allow_rules = self.allow_rules.clone();
        let diffs = self.diffs.clone();
        let hooks = match &self.config_home {
            Some(home) => Arc::new(HooksConfig::load_scoped(home, &workspace_root)),
            None => Arc::clone(&self.hooks),
        };
        let config_roots = self
            .config_home
            .as_ref()
            .map(|home| crate::config_scope::roots(home, &workspace_root))
            .unwrap_or_default();
        let spill_dir = self.spill_dir.clone();
        let tool_timeout = self.tool_timeout;
        let subagents = self.subagents.clone();
        let model = model_override
            .filter(|m| !m.trim().is_empty())
            .or_else(|| message.as_ref().and_then(|m| m.model.clone()))
            .unwrap_or_else(|| self.model.clone());
        let session_id = session_id.to_owned();
        let compactor = session_compactor(Arc::clone(&provider), Some(model.clone()));
        let compaction_service = Arc::new(SessionCompactionService::new(
            store.clone(),
            session_id.clone(),
            compactor,
            Some(Arc::clone(&publisher)),
        ));
        let registry = match build_session_command_registry(Arc::clone(&compaction_service)) {
            Ok(registry) => registry,
            Err(error) => {
                tracing::warn!(%error, "não foi possível registrar o comando /compact");
                return Err(HostError::Internal(error.to_string()));
            }
        };
        tokio::spawn(async move {
            let sink = Arc::new(StoreSessionSink::new(
                session_id.clone(),
                store.clone(),
                Arc::clone(&publisher),
            ));
            let store_sink: Arc<dyn SessionSink> = sink.clone();

            publisher
                .publish(
                    &session_id,
                    "agent.started",
                    serde_json::json!({ "messageId": started_message_id }),
                )
                .await
                .ok();

            // Comandos de slash são executados antes do loop do agente: uma
            // linha que resolve para um comando não chega ao modelo.
            if let Some(current) = &message {
                let tool_context = command_context(current.id.clone());
                match registry.execute(&current.text, &tool_context).await {
                    Ok(Some(output)) => {
                        publisher
                            .publish(
                                &session_id,
                                "command.result",
                                serde_json::json!({ "command": "compact", "text": output }),
                            )
                            .await
                            .ok();
                        sink.append(ChatMessage::assistant(output)).await.ok();
                        store.set_state(&session_id, SessionState::Idle).await.ok();
                        publisher
                            .publish(
                                &session_id,
                                "agent.done",
                                serde_json::json!({ "reason": "Command" }),
                            )
                            .await
                            .ok();
                        return;
                    }
                    Ok(None) => {}
                    Err(error) => {
                        publisher
                            .publish(
                                &session_id,
                                "agent.error",
                                serde_json::json!({ "message": error.to_string() }),
                            )
                            .await
                            .ok();
                        store.set_state(&session_id, SessionState::Idle).await.ok();
                        return;
                    }
                }
            }
            if let Some(current) = &message {
                spawn_session_title_generation(
                    store.clone(),
                    Arc::clone(&provider) as Arc<dyn ChatProvider>,
                    Arc::clone(&publisher),
                    session_id.clone(),
                    current.text.clone(),
                );
            }
            let resolver = Arc::new(
                SessionApprovalResolver::new(
                    session_id.clone(),
                    approvals.clone(),
                    Some(Arc::clone(&publisher)),
                )
                .with_mode(Arc::clone(&approval_mode))
                .with_allow_rules(allow_rules),
            );
            let tools = match build_session_tools_with_mode(
                &workspace_tools,
                &workspace_root,
                resolver.clone(),
                rtk,
                Arc::clone(&approval_mode),
            )
            .await
            {
                Ok(tools) => tools,
                Err(error) => {
                    publisher
                        .publish(
                            &session_id,
                            "agent.error",
                            serde_json::json!({ "message": error }),
                        )
                        .await
                        .ok();
                    return;
                }
            };
            if let Err(error) = crate::session_extras::register_job_tools(&tools, Arc::clone(&jobs))
            {
                tracing::warn!(%error, "não foi possível registrar as tools de job");
            }
            if let Err(error) =
                crate::session_extras::register_schedule_tools(&tools, &schedule, &session_id)
            {
                tracing::warn!(%error, "não foi possível registrar as tools de agendamento");
            }
            let skill_registration =
                crate::session_extras::register_skill_tools(&tools, Arc::clone(&skills));
            if let Err(error) = &skill_registration {
                tracing::warn!(%error, "não foi possível registrar a tool de skills");
            }
            let scoped_mcp = match scoped_mcp_home {
                Some(home) => match McpRuntime::load(&home, &workspace_root).await {
                    Ok(runtime) => Some(runtime),
                    Err(error) => {
                        tracing::warn!(%error, "não foi possível carregar o MCP do workspace");
                        Some(McpRuntime::empty())
                    }
                },
                None => None,
            };
            let mcp_tools = crate::session_extras::register_mcp_tools(
                &tools,
                scoped_mcp.as_ref().unwrap_or(&mcp),
            )
            .await;
            if mcp_tools > 0 {
                tracing::info!(count = mcp_tools, "tools MCP registradas na sessão");
            }
            if let Err(error) =
                crate::session_extras::register_code_tools(&tools, Arc::clone(&ptc), &session_id)
            {
                tracing::warn!(%error, "não foi possível registrar a tool de execução de programas");
            }
            if let Err(error) = planner.register_tools(&tools) {
                tracing::warn!(%error, "não foi possível registrar as tools do planner");
            }
            if let Err(error) =
                crate::session_extras::register_deliverable_tools(&tools, &deliverables)
            {
                tracing::warn!(%error, "não foi possível registrar as tools de entregáveis");
            }
            let question_sink = Arc::new(SessionQuestionSink::new(
                session_id.clone(),
                question_bus,
                Some(Arc::clone(&publisher)),
            ));
            if let Err(error) =
                crate::session_extras::register_question_tools(&tools, question_sink)
            {
                tracing::warn!(%error, "não foi possível registrar a tool de perguntas");
            }
            match crate::session_extras::register_delegation_tools(
                &tools,
                Arc::clone(&provider),
                &model,
                &session_id,
            ) {
                Ok(manager) => {
                    subagents.register(&session_id, manager.clone());
                    if let Err(error) =
                        crate::workflow::register_workflow_tool(&tools, manager, &session_id)
                    {
                        tracing::warn!(%error, "não foi possível registrar a tool de workflow");
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "não foi possível registrar as tools de subagente");
                }
            }
            if let Err(error) = crate::session_extras::register_session_query_tools(
                &tools,
                Arc::new(ivvo_sessionquery::SessionStoreProvider::new(
                    store.clone(),
                )),
            ) {
                tracing::warn!(%error, "não foi possível registrar as tools de consulta de sessões");
            }
            if let Err(error) = install_harness_middleware(
                &tools,
                &session_id,
                &workspace_root,
                &spill_dir,
                &diffs,
                Arc::clone(&publisher),
                Arc::clone(&hooks),
            ) {
                tracing::warn!(%error, "não foi possível instalar o middleware de harness nas tools");
            }
            if let Err(error) =
                crate::timeout::apply_timeout_except(&tools, tool_timeout, BLOCKING_TOOLS)
            {
                tracing::warn!(%error, "não foi possível aplicar o timeout das tools");
            }
            if let Err(error) = crate::session_extras::install_repeat_reminder(&tools) {
                tracing::warn!(%error, "não foi possível instalar o lembrete de tool repetida");
            }
            let mut attachments: Vec<AttachmentInput> = message
                .as_ref()
                .map(|current| current.attachments.clone())
                .unwrap_or_default();
            if let Some(current) = &message {
                for path in crate::config_scope::mentioned_files(&current.text) {
                    if attachments
                        .iter()
                        .any(|item| item.path.as_deref() == Some(path))
                    {
                        continue;
                    }
                    attachments.push(AttachmentInput {
                        name: Path::new(path)
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or(path)
                            .to_owned(),
                        content: None,
                        path: Some(path.to_owned()),
                        encoding: AttachmentEncoding::Utf8,
                    });
                }
            }
            if let Some(rendered_attachments) = persist_and_render_attachments(
                &workspace_root,
                &attachments,
                publisher.as_ref(),
                &session_id,
            )
            .await
            {
                let _ = store_sink
                    .append(ChatMessage::user(format!(
                        "Anexos da mensagem atual:\n{rendered_attachments}"
                    )))
                    .await;
            }
            let skill_contents = if let Some(current) = &message {
                crate::config_scope::mentioned_skills(&current.text)
                    .into_iter()
                    .filter_map(|name| skills.get(name))
                    .filter(|skill| skill.invocation.user_invocable)
                    .map(ivvo_skill::render_skill_content)
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            if !skill_contents.is_empty()
                && let Err(error) = store_sink
                    .append(ChatMessage::user(skill_contents.join("\n\n")))
                    .await
            {
                publisher
                    .publish(
                        &session_id,
                        "agent.error",
                        serde_json::json!({ "message": error.to_string() }),
                    )
                    .await
                    .ok();
                store.set_state(&session_id, SessionState::Idle).await.ok();
                if let Some(mcp) = &scoped_mcp {
                    mcp.stop_all().await;
                }
                return;
            }
            let context_budget =
                context_budget_for_model(provider.model_context_length(&model).await);
            let compaction_sink = Arc::new(ContextCompactionSink::new(
                store_sink,
                default_pruner(),
                Arc::clone(&compaction_service),
                context_budget,
            ));
            let mut context_sink = crate::context::ContextSessionSink::new(
                compaction_sink,
                crate::context::context_runtime(&workspace_root),
            )
            .with_config_roots(config_roots);
            if skill_registration.is_ok() {
                context_sink = context_sink.with_skill_catalog(&skills);
            }
            let read_goal = move || {
                let state = planner.state();
                state
                    .current_goal_id
                    .and_then(|id| state.goals.iter().find(|goal| goal.id == id))
                    .filter(|goal| matches!(goal.status, ivvo_planner::GoalStatus::Active))
                    .map(crate::planner::goal_context)
            };
            let loop_instance = AgentLoop::new(
                Arc::new(context_sink),
                provider,
                tools,
                ApprovalPolicy::Dynamic(approval_mode),
            )
            .with_approval_resolver(resolver)
            .with_active_goal(read_goal)
            .with_config(AgentLoopConfig {
                model: Some(model),
                plan_mode,
                ..AgentLoopConfig::default()
            });
            let cancellation = loop_instance.cancellation_token();
            cancellations.register(&session_id, cancellation.clone());
            publisher
                .publish(&session_id, "agent.ready", serde_json::json!({}))
                .await
                .ok();
            let monitor = cancellation.clone();
            let monitored = tokio::spawn(async move { monitor.cancelled().await });
            let result = loop_instance.run().await;
            if let Some(mcp) = &scoped_mcp {
                mcp.stop_all().await;
            }
            cancellation.cancel();
            monitored.abort();
            approvals.clear_session(&session_id);
            let stop_reason = match &result {
                Ok(outcome) => format!("{:?}", outcome.reason),
                Err(_) => "Error".to_owned(),
            };
            hooks
                .run_on_stop(&session_id, &workspace_root, &stop_reason)
                .await;
            match result {
                Ok(outcome) => {
                    publisher
                        .publish(
                            &session_id,
                            "agent.done",
                            serde_json::json!({ "reason": format!("{:?}", outcome.reason) }),
                        )
                        .await
                        .ok();
                }
                Err(error) => {
                    publisher
                        .publish(
                            &session_id,
                            "agent.error",
                            serde_json::json!({ "message": error.to_string() }),
                        )
                        .await
                        .ok();
                }
            }
        });
        Ok(())
    }
}

#[async_trait::async_trait]
impl AgentLauncher for RuntimeAgentLauncher {
    async fn launch(&self, session_id: &str, message: UserMessage) -> Result<(), HostError> {
        let plan_mode = message.plan_mode;
        let started_message_id = message.id.clone();
        self.launch_inner(
            session_id,
            Some(message),
            started_message_id,
            None,
            plan_mode,
        )
        .await
    }

    async fn continue_session(
        &self,
        session_id: &str,
        model: Option<String>,
        plan_mode: bool,
    ) -> Result<(), HostError> {
        let started_message_id = self
            .store
            .open_session(session_id)
            .await
            .ok()
            .and_then(|session| {
                session
                    .messages
                    .iter()
                    .rev()
                    .find(|m| m.role == MessageRole::User)
                    .map(|m| m.id.clone())
            })
            .unwrap_or_default();
        self.launch_inner(session_id, None, started_message_id, model, plan_mode)
            .await
    }

    fn list_subagents(&self, session_id: &str) -> Result<serde_json::Value, HostError> {
        self.subagents.list(session_id)
    }

    fn subagent_activity(
        &self,
        session_id: &str,
        child_id: &str,
    ) -> Result<serde_json::Value, HostError> {
        self.subagents.activity(session_id, child_id)
    }

    async fn interrupt_subagent(&self, session_id: &str, child_id: &str) -> Result<(), HostError> {
        self.subagents.interrupt(session_id, child_id).await
    }

    fn forget_subagents(&self, session_id: &str) {
        self.subagents.forget(session_id);
    }

    async fn btw(&self, session_id: &str, request: BtwRequest) -> Result<BtwResponse, HostError> {
        let session = self
            .store
            .open_session(session_id)
            .await
            .map_err(|error| match error {
                ivvo_session::SessionError::SessionNotFound(id) => HostError::NotFound(id),
                other => HostError::Internal(other.to_string()),
            })?;

        let chosen_model = request
            .model
            .filter(|m| !m.trim().is_empty())
            .or(session.model.clone())
            .unwrap_or_else(|| self.model.clone());

        let mut messages = vec![ChatMessage::system(
            "You are answering a non-blocking /btw side question using only the existing conversation context. \
             Be concise, accurate, and do not assume tools will be executed.",
        )];
        for msg in &session.messages {
            messages.push(store_message_to_chat(msg));
        }
        messages.push(ChatMessage::user(request.question));

        let mut stream = self
            .provider
            .stream(AgentChatRequest {
                model: Some(chosen_model.clone()),
                messages,
                tools: Vec::new(),
            })
            .await
            .map_err(|error| HostError::Unavailable(error.to_string()))?;

        let mut answer = String::new();
        while let Some(item) = stream.next().await {
            match item {
                Ok(ProviderEvent::TextDelta { text }) => answer.push_str(&text),
                Ok(ProviderEvent::Done) => break,
                Err(error) => return Err(HostError::Unavailable(error.to_string())),
                _ => {}
            }
        }
        Ok(BtwResponse {
            answer,
            model: Some(chosen_model),
        })
    }
}

fn store_message_to_chat(message: &StoreMessage) -> ChatMessage {
    let role = match message.role {
        MessageRole::System => Role::System,
        MessageRole::User => Role::User,
        MessageRole::Assistant => Role::Assistant,
        MessageRole::Tool => Role::Tool,
    };
    let content = message
        .blocks
        .iter()
        .map(|block| match block {
            MessageBlock::Text { text } | MessageBlock::Reasoning { text } => {
                ContentBlock::Text { text: text.clone() }
            }
            MessageBlock::ToolCall {
                call_id,
                name,
                arguments,
            } => ContentBlock::ToolCall {
                call: ivvo_agent::types::ToolCall::new(call_id, name, arguments.clone()),
            },
            MessageBlock::ToolResult {
                call_id,
                content,
                is_error,
            } => ContentBlock::ToolResult {
                result: ToolCallResult {
                    call_id: call_id.clone(),
                    content: vec![ContentBlock::Text {
                        text: content.clone(),
                    }],
                    is_error: *is_error,
                    metadata: serde_json::Map::new(),
                },
            },
        })
        .collect();
    ChatMessage { role, content }
}

fn resolve_tool_timeout(
    explicit: Option<std::time::Duration>,
    settings: Option<&serde_json::Value>,
) -> std::time::Duration {
    if let Some(timeout) = explicit {
        return timeout.max(std::time::Duration::from_millis(100));
    }
    if let Ok(raw) = ivvo_paths::var("IVVO_TOOL_TIMEOUT_MS")
        && let Ok(ms) = raw.trim().parse::<u64>()
        && ms >= 100
    {
        return std::time::Duration::from_millis(ms);
    }
    if let Ok(raw) = ivvo_paths::var("IVVO_TOOL_TIMEOUT_SECS")
        && let Ok(secs) = raw.trim().parse::<u64>()
        && secs >= 1
    {
        return std::time::Duration::from_secs(secs);
    }
    if let Some(ms) = settings
        .and_then(|s| s.get("toolTimeoutMs"))
        .and_then(serde_json::Value::as_u64)
        && ms >= 100
    {
        return std::time::Duration::from_millis(ms);
    }
    if let Some(secs) = settings
        .and_then(|s| s.get("toolTimeoutSecs"))
        .and_then(serde_json::Value::as_u64)
        && secs >= 1
    {
        return std::time::Duration::from_secs(secs);
    }
    crate::timeout::DEFAULT_TOOL_TIMEOUT
}

#[async_trait::async_trait]
impl ScheduleDeliveryTarget for RuntimeAgentLauncher {
    async fn deliver(&self, session_id: &str, text: &str) -> Result<(), HostError> {
        let message_id = format!("schedule-message-{}", uuid::Uuid::new_v4());
        append_scheduled_message(
            &self.store,
            self.publisher.as_ref(),
            session_id,
            &message_id,
            text,
        )
        .await?;
        self.launch(
            session_id,
            UserMessage {
                id: message_id,
                text: text.to_owned(),
                model: None,
                plan_mode: false,
                attachments: Vec::new(),
            },
        )
        .await
    }
}

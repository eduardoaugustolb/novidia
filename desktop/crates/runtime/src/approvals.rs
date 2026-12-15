use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ivvo_agent::approval::{
    ApprovalError, ApprovalMode as AgentApprovalMode, ApprovalResolver, SharedApprovalMode,
    read_approval_mode, set_approval_mode, shared_approval_mode, tool_auto_approved_in_mode,
};
use ivvo_agent::types::{ApprovalDecision, ApprovalRequest};
use ivvo_host::{
    ApprovalMode as HostApprovalMode, ApprovalOutcome, ApproveToolRequest, EventPublisher,
    HostError, PendingApproval, format_tool_natural_summary,
};
use serde_json::{Value, json};
use tokio::sync::oneshot;

/// Session-scoped allow rules granted via `allow_session` decisions.
#[derive(Clone, Default)]
pub struct SessionAllowRules {
    inner: Arc<Mutex<HashMap<String, Vec<AllowRule>>>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum AllowRule {
    CommandPrefix {
        tool: String,
        prefix: String,
    },
    ToolOperation {
        tool: String,
        operation: Option<String>,
    },
}

impl SessionAllowRules {
    /// Records an allow rule for `(session_id, tool_name, arguments)`.
    pub fn allow(&self, session_id: &str, tool_name: &str, arguments: &Value) {
        let rule = if is_shell_tool(tool_name) {
            if let Some(cmd) = arguments.get("command").and_then(Value::as_str) {
                AllowRule::CommandPrefix {
                    tool: tool_name.to_owned(),
                    prefix: extract_command_prefix(cmd),
                }
            } else {
                AllowRule::ToolOperation {
                    tool: tool_name.to_owned(),
                    operation: Some("command".to_owned()),
                }
            }
        } else {
            let operation = arguments
                .get("operation")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| default_operation(tool_name).map(str::to_owned));
            AllowRule::ToolOperation {
                tool: tool_name.to_owned(),
                operation,
            }
        };

        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let rules = guard.entry(session_id.to_owned()).or_default();
        if !rules.contains(&rule) {
            rules.push(rule);
        }
    }

    /// Returns whether `(tool_name, arguments)` is permitted by a rule in `session_id`.
    pub fn is_allowed(&self, session_id: &str, tool_name: &str, arguments: &Value) -> bool {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(rules) = guard.get(session_id) else {
            return false;
        };
        rules.iter().any(|rule| match rule {
            AllowRule::CommandPrefix { tool, prefix } => {
                if tool != tool_name && !(is_shell_tool(tool) && is_shell_tool(tool_name)) {
                    return false;
                }
                let Some(cmd) = arguments.get("command").and_then(Value::as_str) else {
                    return false;
                };
                command_matches_prefix(cmd, prefix)
            }
            AllowRule::ToolOperation { tool, operation } => {
                if tool != tool_name {
                    return false;
                }
                match operation {
                    None => true,
                    Some(op) => {
                        let req_op = arguments
                            .get("operation")
                            .and_then(Value::as_str)
                            .or_else(|| default_operation(tool_name));
                        req_op == Some(op.as_str())
                    }
                }
            }
        })
    }

    /// Clears all session-scoped rules for `session_id`.
    pub fn clear_session(&self, session_id: &str) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(session_id);
    }
}

fn is_shell_tool(name: &str) -> bool {
    matches!(name, "run_command" | "bash" | "shell")
}

fn default_operation(tool_name: &str) -> Option<&'static str> {
    match tool_name {
        "write_file" | "write" => Some("write"),
        "edit_file" | "edit" => Some("edit"),
        "delete_file" | "delete" => Some("delete"),
        "create_directory" | "mkdir" => Some("create_directory"),
        "move_file" | "move" => Some("move"),
        "run_command" | "bash" | "shell" => Some("command"),
        _ => None,
    }
}

fn has_shell_chaining(cmd: &str) -> bool {
    cmd.contains("&&")
        || cmd.contains("||")
        || cmd.contains(';')
        || cmd.contains('|')
        || cmd.contains("$(")
        || cmd.contains('`')
}

pub(crate) fn extract_command_prefix(cmd: &str) -> String {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if has_shell_chaining(trimmed) {
        return trimmed.to_owned();
    }
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if tokens.is_empty() {
        return String::new();
    }
    let multi_subcommand = matches!(
        tokens[0],
        "cargo"
            | "git"
            | "npm"
            | "bun"
            | "pnpm"
            | "yarn"
            | "docker"
            | "kubectl"
            | "pip"
            | "uv"
            | "python"
            | "python3"
            | "go"
            | "rustup"
    );
    if multi_subcommand && tokens.len() >= 2 && !tokens[1].starts_with('-') {
        format!("{} {}", tokens[0], tokens[1])
    } else {
        tokens[0].to_owned()
    }
}

fn command_matches_prefix(cmd: &str, prefix: &str) -> bool {
    let trimmed = cmd.trim();
    if prefix.is_empty() {
        return false;
    }
    if trimmed == prefix {
        return true;
    }
    if !has_shell_chaining(prefix) && has_shell_chaining(trimmed) {
        return false;
    }
    trimmed.starts_with(prefix)
        && trimmed[prefix.len()..]
            .chars()
            .next()
            .is_some_and(char::is_whitespace)
}

pub fn to_host_approval_mode(mode: AgentApprovalMode) -> HostApprovalMode {
    match mode {
        AgentApprovalMode::Normal => HostApprovalMode::Normal,
        AgentApprovalMode::AcceptEdits => HostApprovalMode::AcceptEdits,
        AgentApprovalMode::Yolo => HostApprovalMode::Yolo,
    }
}

pub fn to_agent_approval_mode(mode: HostApprovalMode) -> AgentApprovalMode {
    match mode {
        HostApprovalMode::Normal => AgentApprovalMode::Normal,
        HostApprovalMode::AcceptEdits => AgentApprovalMode::AcceptEdits,
        HostApprovalMode::Yolo => AgentApprovalMode::Yolo,
    }
}

struct Pending {
    session_id: String,
    tool: String,
    arguments: Value,
    created_at: String,
    sender: oneshot::Sender<ApprovalDecision>,
}

#[derive(Clone, Default)]
pub struct PendingApprovalRegistry {
    inner: Arc<Mutex<HashMap<String, Pending>>>,
}

impl PendingApprovalRegistry {
    pub fn pending(&self, approval_id: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains_key(approval_id)
    }

    pub fn pending_ids(&self) -> Vec<String> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .keys()
            .cloned()
            .collect()
    }

    /// Lista as aprovações pendentes com a tool e a sessão que as pediram.
    pub fn pending_approvals(&self) -> Vec<PendingApproval> {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut approvals: Vec<PendingApproval> = inner
            .iter()
            .map(|(id, entry)| build_pending_approval(id, entry))
            .collect();
        approvals.sort_by(|left, right| left.id.cmp(&right.id));
        approvals
    }

    /// Retorna a primeira aprovação pendente da sessão informada, se houver.
    pub fn pending_for_session(&self, session_id: &str) -> Option<PendingApproval> {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut matches: Vec<PendingApproval> = inner
            .iter()
            .filter(|(_, entry)| entry.session_id == session_id)
            .map(|(id, entry)| build_pending_approval(id, entry))
            .collect();
        matches.sort_by(|left, right| left.id.cmp(&right.id));
        matches.into_iter().next()
    }

    /// Remove uma aprovação pendente pelo identificador, se ainda existir.
    pub fn remove(&self, approval_id: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(approval_id)
            .is_some()
    }

    /// Remove as aprovações pendentes de uma sessão.
    ///
    /// Usado quando o turno termina: a UI não deve mostrar aprovações que o
    /// agente já abandonou.
    pub fn clear_session(&self, session_id: &str) -> usize {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let ids: Vec<String> = inner
            .iter()
            .filter(|(_, entry)| entry.session_id == session_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in &ids {
            inner.remove(id);
        }
        ids.len()
    }

    /// Registra uma aprovação pendente para a sessão.
    pub fn register(
        &self,
        request: &ApprovalRequest,
        session_id: &str,
        sender: oneshot::Sender<ApprovalDecision>,
    ) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                request.id.clone(),
                Pending {
                    session_id: session_id.to_owned(),
                    tool: request.tool_name.clone(),
                    arguments: request.arguments.clone().unwrap_or(Value::Null),
                    created_at: chrono::Utc::now().to_rfc3339(),
                    sender,
                },
            );
    }

    fn resolve_id(&self, approval_id: Option<&str>, session_id: Option<&str>) -> Option<String> {
        let pending = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(id) = approval_id
            && pending.contains_key(id)
        {
            return Some(id.to_owned());
        }
        if let Some(session_id) = session_id {
            return pending
                .iter()
                .find(|(_, entry)| entry.session_id == session_id)
                .map(|(id, _)| id.clone());
        }
        None
    }
}

fn build_pending_approval(id: &str, entry: &Pending) -> PendingApproval {
    let summary = format_tool_natural_summary(&entry.tool, &entry.arguments);
    PendingApproval {
        id: id.to_owned(),
        tool: entry.tool.clone(),
        arguments: entry.arguments.clone(),
        created_at: entry.created_at.clone(),
        session_id: Some(entry.session_id.clone()),
        human_title: Some(summary.human_title),
        human_description: Some(summary.human_description),
        target: summary.target,
        risk_level: Some(summary.risk_level),
        diff_stats: summary.diff_stats,
    }
}

#[derive(Clone)]
pub struct Approvals {
    pending: PendingApprovalRegistry,
    mode: SharedApprovalMode,
    allow_rules: SessionAllowRules,
    settings: Option<Arc<ivvo_host::SettingsStore>>,
}

impl Approvals {
    pub fn new(pending: PendingApprovalRegistry) -> Self {
        Self {
            pending,
            mode: shared_approval_mode(AgentApprovalMode::Normal),
            allow_rules: SessionAllowRules::default(),
            settings: None,
        }
    }

    pub fn with_mode_and_rules(
        pending: PendingApprovalRegistry,
        mode: SharedApprovalMode,
        allow_rules: SessionAllowRules,
    ) -> Self {
        Self {
            pending,
            mode,
            allow_rules,
            settings: None,
        }
    }

    /// Persists every mode change into the host settings document, so the
    /// approval mode chosen in one session survives host restarts instead
    /// of always falling back to Normal.
    pub fn with_settings_store(mut self, settings: Arc<ivvo_host::SettingsStore>) -> Self {
        self.settings = Some(settings);
        self
    }

    pub fn pending(&self) -> &PendingApprovalRegistry {
        &self.pending
    }

    pub fn mode(&self) -> &SharedApprovalMode {
        &self.mode
    }

    pub fn allow_rules(&self) -> &SessionAllowRules {
        &self.allow_rules
    }
}

pub struct SessionApprovalResolver {
    session_id: String,
    pending: PendingApprovalRegistry,
    publisher: Option<Arc<dyn EventPublisher>>,
    mode: SharedApprovalMode,
    allow_rules: SessionAllowRules,
}

impl SessionApprovalResolver {
    pub fn new(
        session_id: impl Into<String>,
        pending: PendingApprovalRegistry,
        publisher: Option<Arc<dyn EventPublisher>>,
    ) -> Self {
        Self {
            session_id: session_id.into(),
            pending,
            publisher,
            mode: shared_approval_mode(AgentApprovalMode::Normal),
            allow_rules: SessionAllowRules::default(),
        }
    }

    pub fn with_mode(mut self, mode: SharedApprovalMode) -> Self {
        self.mode = mode;
        self
    }

    pub fn with_allow_rules(mut self, allow_rules: SessionAllowRules) -> Self {
        self.allow_rules = allow_rules;
        self
    }
}

struct PendingGuard {
    pending: PendingApprovalRegistry,
    id: String,
    active: bool,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        if self.active {
            self.pending.remove(&self.id);
        }
    }
}

#[async_trait]
impl ApprovalResolver for SessionApprovalResolver {
    async fn resolve(&self, request: ApprovalRequest) -> Result<ApprovalDecision, ApprovalError> {
        let args = request.arguments.clone().unwrap_or(Value::Null);
        let mode = read_approval_mode(&self.mode);
        if tool_auto_approved_in_mode(mode, &request.tool_name)
            || self
                .allow_rules
                .is_allowed(&self.session_id, &request.tool_name, &args)
        {
            return Ok(ApprovalDecision::Approved);
        }

        let (sender, receiver) = oneshot::channel();
        self.pending.register(&request, &self.session_id, sender);
        let mut guard = PendingGuard {
            pending: self.pending.clone(),
            id: request.id.clone(),
            active: true,
        };
        if let Some(publisher) = &self.publisher {
            let summary = format_tool_natural_summary(&request.tool_name, &args);
            publisher
                .publish(
                    &self.session_id,
                    "approval.requested",
                    json!({
                        "id": request.id,
                        "tool": request.tool_name,
                        "callId": request.call_id,
                        "requestReady": true,
                        "arguments": args,
                        "humanTitle": summary.human_title,
                        "humanDescription": summary.human_description,
                        "target": summary.target,
                        "riskLevel": summary.risk_level,
                        "diffStats": summary.diff_stats,
                    }),
                )
                .await
                .map_err(|error| ApprovalError::Failed(error.to_string()))?;
        }
        let result = receiver
            .await
            .map_err(|_| ApprovalError::Failed("approval channel closed".to_owned()));
        guard.active = false;
        if let Some(publisher) = &self.publisher
            && let Ok(decision) = &result
        {
            let _ = publisher
                .publish(
                    &self.session_id,
                    "approval.resolved",
                    serde_json::json!({ "id": request.id, "decision": decision }),
                )
                .await;
        }
        result
    }
}

#[async_trait]
impl ivvo_host::ApprovalProvider for Approvals {
    async fn pending(&self) -> Vec<PendingApproval> {
        self.pending.pending_approvals()
    }

    async fn approval_mode(&self) -> HostApprovalMode {
        to_host_approval_mode(read_approval_mode(&self.mode))
    }

    async fn set_approval_mode(
        &self,
        mode: HostApprovalMode,
    ) -> Result<HostApprovalMode, HostError> {
        set_approval_mode(&self.mode, to_agent_approval_mode(mode));
        if let Some(settings) = &self.settings {
            let persisted =
                serde_json::to_value(to_agent_approval_mode(mode)).unwrap_or(Value::Null);
            if let Err(error) = settings.apply(&json!({ "approvalMode": persisted })).await {
                tracing::warn!(%error, "não foi possível persistir o modo de aprovação");
            }
        }
        Ok(mode)
    }

    async fn approve(
        &self,
        tool: &str,
        request: ApproveToolRequest,
    ) -> Result<ApprovalOutcome, HostError> {
        let approval_id = self
            .pending
            .resolve_id(
                request.approval_id.as_deref(),
                request.session_id.as_deref(),
            )
            .ok_or_else(|| HostError::NotFound("pending approval".to_owned()))?;
        let approved = request.effective_approved();
        let allows_session = request.allows_session();
        let decision = if approved {
            ApprovalDecision::Approved
        } else {
            ApprovalDecision::denied("execução recusada pelo usuário")
        };
        let pending = self
            .pending
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&approval_id)
            .ok_or_else(|| HostError::NotFound("pending approval".to_owned()))?;
        if allows_session {
            self.allow_rules
                .allow(&pending.session_id, &pending.tool, &pending.arguments);
        }
        pending
            .sender
            .send(decision)
            .map_err(|_| HostError::Conflict("approval was already resolved".to_owned()))?;
        Ok(ApprovalOutcome {
            tool: if tool.is_empty() {
                pending.tool
            } else {
                tool.to_owned()
            },
            approval_id: Some(approval_id),
            session_id: request.session_id.or(Some(pending.session_id)),
            approved,
            decision: request.decision,
        })
    }
}

pub fn approval_payload(value: &Value) -> Option<String> {
    value.get("id").and_then(Value::as_str).map(str::to_owned)
}

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use novidia_agent::approval::{ApprovalError, ApprovalResolver};
use novidia_agent::types::{ApprovalDecision, ApprovalRequest};
use novidia_host::{
    ApprovalOutcome, ApproveToolRequest, EventPublisher, HostError, PendingApproval,
};
use serde_json::Value;
use tokio::sync::oneshot;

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
            .map(|(id, entry)| PendingApproval {
                id: id.clone(),
                tool: entry.tool.clone(),
                arguments: entry.arguments.clone(),
                created_at: entry.created_at.clone(),
                session_id: Some(entry.session_id.clone()),
            })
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
            .map(|(id, entry)| PendingApproval {
                id: id.clone(),
                tool: entry.tool.clone(),
                arguments: entry.arguments.clone(),
                created_at: entry.created_at.clone(),
                session_id: Some(entry.session_id.clone()),
            })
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

#[derive(Clone)]
pub struct Approvals {
    pending: PendingApprovalRegistry,
}

impl Approvals {
    pub fn new(pending: PendingApprovalRegistry) -> Self {
        Self { pending }
    }

    pub fn pending(&self) -> &PendingApprovalRegistry {
        &self.pending
    }
}

pub struct SessionApprovalResolver {
    session_id: String,
    pending: PendingApprovalRegistry,
    publisher: Option<Arc<dyn EventPublisher>>,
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
        }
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
        let (sender, receiver) = oneshot::channel();
        self.pending.register(&request, &self.session_id, sender);
        let mut guard = PendingGuard {
            pending: self.pending.clone(),
            id: request.id.clone(),
            active: true,
        };
        if let Some(publisher) = &self.publisher {
            publisher
                .publish(
                    &self.session_id,
                    "approval.requested",
                    serde_json::json!({
                        "id": request.id,
                        "tool": request.tool_name,
                        "callId": request.call_id,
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
impl novidia_host::ApprovalProvider for Approvals {
    async fn pending(&self) -> Vec<PendingApproval> {
        self.pending.pending_approvals()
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
        let decision = if request.approved {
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
            approved: request.approved,
        })
    }
}

pub fn approval_payload(value: &Value) -> Option<String> {
    value.get("id").and_then(Value::as_str).map(str::to_owned)
}

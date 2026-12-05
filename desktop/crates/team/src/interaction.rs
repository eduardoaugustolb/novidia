//! Modos de interação e fluxo de aprovação.
//!
//! O modo controla o que acontece quando uma operação precisa de aprovação:
//! execução automática, pergunta ao usuário, delegação a outro agente ou
//! restrição a operações somente leitura.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::TeamError;
use crate::guard::ToolInvocation;
use crate::subagent::{AgentExecutor, AgentId, AgentRequest};

/// Modo de interação da sessão.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InteractionMode {
    /// Executa sem perguntar (o guarda ainda pode bloquear).
    Auto,
    /// Pergunta ao usuário antes de executar.
    Ask,
    /// Delega a operação a outro agente.
    Delegate,
    /// Permite apenas operações somente leitura.
    ReadOnly,
}

impl InteractionMode {
    /// Nome estável do modo.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            InteractionMode::Auto => "auto",
            InteractionMode::Ask => "perguntar",
            InteractionMode::Delegate => "delegar",
            InteractionMode::ReadOnly => "somente_leitura",
        }
    }
}

/// Política de interação aplicada a uma sessão.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InteractionPolicy {
    /// Modo vigente.
    pub mode: InteractionMode,
    /// Ferramentas que exigem aprovação; lista vazia significa "todas".
    #[serde(default)]
    pub approval_tools: Vec<String>,
    /// Ferramentas permitidas no modo somente leitura.
    #[serde(default)]
    pub read_only_tools: Vec<String>,
    /// Agente que recebe as delegações.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegate_to: Option<AgentId>,
}

impl Default for InteractionPolicy {
    fn default() -> Self {
        Self {
            mode: InteractionMode::Auto,
            approval_tools: Vec::new(),
            read_only_tools: default_read_only_tools(),
            delegate_to: None,
        }
    }
}

/// Ferramentas consideradas somente leitura por padrão.
fn default_read_only_tools() -> Vec<String> {
    ["read", "list", "ls", "grep", "glob", "search", "view"]
        .iter()
        .map(|name| (*name).to_string())
        .collect()
}

impl InteractionPolicy {
    /// Política para um modo, com a lista padrão de ferramentas somente
    /// leitura.
    #[must_use]
    pub fn new(mode: InteractionMode) -> Self {
        Self {
            mode,
            ..Self::default()
        }
    }

    /// Define as ferramentas que exigem aprovação.
    #[must_use]
    pub fn with_approval_tools(mut self, tools: Vec<String>) -> Self {
        self.approval_tools = tools;
        self
    }

    /// Define as ferramentas permitidas no modo somente leitura.
    #[must_use]
    pub fn with_read_only_tools(mut self, tools: Vec<String>) -> Self {
        self.read_only_tools = tools;
        self
    }

    /// Define o agente que recebe as delegações.
    #[must_use]
    pub fn with_delegate(mut self, agent: AgentId) -> Self {
        self.delegate_to = Some(agent);
        self
    }

    /// Informa se a ferramenta exige aprovação neste modo.
    #[must_use]
    pub fn requires_approval(&self, tool: &str) -> bool {
        match self.mode {
            InteractionMode::Auto | InteractionMode::ReadOnly => false,
            InteractionMode::Ask | InteractionMode::Delegate => {
                if self.approval_tools.is_empty() {
                    true
                } else {
                    self.approval_tools
                        .iter()
                        .any(|pattern| crate::guard::glob_match(pattern, tool))
                }
            }
        }
    }

    /// Decide o que fazer com uma operação, sem executar nada.
    ///
    /// No modo `Ask` a decisão vira `NeedsApproval`; o aprovador é chamado
    /// depois por [`InteractionPolicy::authorize`].
    #[must_use]
    pub fn decide(&self, invocation: &ToolInvocation) -> InteractionDecision {
        match self.mode {
            InteractionMode::Auto => InteractionDecision::Allowed {
                reason: "modo automático".to_string(),
            },
            InteractionMode::ReadOnly => {
                if self.is_read_only(&invocation.tool) {
                    InteractionDecision::Allowed {
                        reason: "operação somente leitura".to_string(),
                    }
                } else {
                    InteractionDecision::Denied {
                        reason: format!(
                            "modo somente leitura bloqueia a ferramenta {}",
                            invocation.tool
                        ),
                    }
                }
            }
            InteractionMode::Ask => {
                if self.requires_approval(&invocation.tool) {
                    InteractionDecision::NeedsApproval {
                        request: ApprovalRequest::new(invocation),
                    }
                } else {
                    InteractionDecision::Allowed {
                        reason: "ferramenta dispensada de aprovação".to_string(),
                    }
                }
            }
            InteractionMode::Delegate => {
                if self.requires_approval(&invocation.tool) {
                    match &self.delegate_to {
                        Some(agent) => InteractionDecision::Delegated { to: agent.clone() },
                        None => InteractionDecision::Denied {
                            reason: "modo delegar sem agente destinatário".to_string(),
                        },
                    }
                } else {
                    InteractionDecision::Allowed {
                        reason: "ferramenta dispensada de delegação".to_string(),
                    }
                }
            }
        }
    }

    /// Executa o fluxo completo de autorização.
    ///
    /// - `Auto` e `ReadOnly` não chamam o aprovador.
    /// - `Ask` chama o aprovador; sem aprovador, ou com resposta
    ///   `Unavailable`, a operação é negada (falha fechada).
    /// - `Delegate` executa a operação no agente destinatário.
    pub async fn authorize(
        &self,
        invocation: &ToolInvocation,
        approver: Option<&dyn Approver>,
        delegate: Option<&dyn AgentExecutor>,
    ) -> Result<InteractionOutcome, TeamError> {
        match self.decide(invocation) {
            InteractionDecision::Allowed { reason } => Ok(InteractionOutcome {
                decision: InteractionDecision::Allowed { reason },
                output: None,
            }),
            InteractionDecision::Denied { reason } => Ok(InteractionOutcome {
                decision: InteractionDecision::Denied { reason },
                output: None,
            }),
            InteractionDecision::NeedsApproval { request } => {
                let Some(approver) = approver else {
                    return Err(TeamError::ApprovalUnavailable);
                };
                match approver.request(request.clone()).await? {
                    ApprovalOutcome::Allowed => Ok(InteractionOutcome {
                        decision: InteractionDecision::Allowed {
                            reason: "aprovado pelo usuário".to_string(),
                        },
                        output: None,
                    }),
                    ApprovalOutcome::Denied => Err(TeamError::ApprovalDenied),
                    ApprovalOutcome::Cancelled => Err(TeamError::Cancelled),
                    ApprovalOutcome::Unavailable => Err(TeamError::ApprovalUnavailable),
                }
            }
            InteractionDecision::Delegated { to } => {
                let Some(executor) = delegate else {
                    return Err(TeamError::Execution(
                        "modo delegar exige um executor de agente".to_string(),
                    ));
                };
                let output = executor
                    .execute(AgentRequest {
                        agent_id: to.clone(),
                        role: "delegado".to_string(),
                        model: None,
                        task: format!(
                            "executar a ferramenta {} solicitada pelo agente principal",
                            invocation.tool
                        ),
                        description: invocation
                            .command
                            .clone()
                            .or_else(|| {
                                invocation
                                    .path
                                    .as_ref()
                                    .map(|path| path.to_string_lossy().to_string())
                            })
                            .unwrap_or_default(),
                        context: Vec::new(),
                        output_schema: None,
                        required_write_scopes: Vec::new(),
                    })
                    .await?;
                Ok(InteractionOutcome {
                    decision: InteractionDecision::Delegated { to },
                    output: Some(output),
                })
            }
        }
    }

    fn is_read_only(&self, tool: &str) -> bool {
        self.read_only_tools
            .iter()
            .any(|pattern| crate::guard::glob_match(pattern, tool))
    }
}

/// Resultado de uma aprovação.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalOutcome {
    /// Operações liberada uma única vez.
    Allowed,
    /// Operação recusada.
    Denied,
    /// A pergunta foi cancelada.
    Cancelled,
    /// Não havia aprovador disponível (falha fechada).
    Unavailable,
}

/// Pedido de aprovação enviado ao usuário.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    /// Identificador único do pedido.
    pub id: String,
    /// Ferramenta que exige aprovação.
    pub tool: String,
    /// Argumentos da chamada.
    #[serde(default)]
    pub arguments: serde_json::Value,
    /// Caminho afetado, quando houver.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<std::path::PathBuf>,
    /// Comando executado, quando houver.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Agente que pediu a aprovação.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentId>,
    /// Motivo exibido ao usuário.
    #[serde(default)]
    pub reason: String,
}

impl ApprovalRequest {
    /// Cria um pedido a partir da invocação.
    #[must_use]
    pub fn new(invocation: &ToolInvocation) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            tool: invocation.tool.clone(),
            arguments: invocation.arguments.clone(),
            path: invocation.path.clone(),
            command: invocation.command.clone(),
            agent: invocation.agent.clone(),
            reason: format!("a ferramenta {} precisa de aprovação", invocation.tool),
        }
    }
}

/// Aprovador (callback assíncrono) do fluxo de aprovação.
#[async_trait]
pub trait Approver: Send + Sync {
    /// Recebe o pedido e devolve a decisão.
    async fn request(&self, request: ApprovalRequest) -> Result<ApprovalOutcome, TeamError>;
}

/// Decisão do fluxo de interação.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum InteractionDecision {
    /// Operação permitida.
    Allowed {
        /// Motivo da permissão.
        reason: String,
    },
    /// Operação bloqueada.
    Denied {
        /// Motivo do bloqueio.
        reason: String,
    },
    /// Operação aguardando aprovação do usuário.
    NeedsApproval {
        /// Pedido enviado ao aprovador.
        request: ApprovalRequest,
    },
    /// Operação delegada a outro agente.
    Delegated {
        /// Agente destinatário.
        to: AgentId,
    },
}

/// Resultado do fluxo de interação.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InteractionOutcome {
    /// Decisão tomada.
    pub decision: InteractionDecision,
    /// Saída do agente delegado, quando houver.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<crate::subagent::AgentOutput>,
}

/// Futura devolvida por um callback de aprovação.
pub type ApprovalFuture = Pin<Box<dyn Future<Output = ApprovalOutcome> + Send>>;

/// Callback assíncrono que decide um pedido de aprovação.
pub type ApprovalCallback = Arc<dyn Fn(ApprovalRequest) -> ApprovalFuture + Send + Sync>;

/// Aprovador simples baseado em callback assíncrono com tempo de vida
/// estática.
pub struct CallbackApprover {
    callback: ApprovalCallback,
}

impl CallbackApprover {
    /// Cria um aprovador a partir de um callback.
    #[must_use]
    pub fn new(
        callback: impl Fn(ApprovalRequest) -> ApprovalFuture + Send + Sync + 'static,
    ) -> Self {
        Self {
            callback: Arc::new(callback),
        }
    }
}

#[async_trait]
impl Approver for CallbackApprover {
    async fn request(&self, request: ApprovalRequest) -> Result<ApprovalOutcome, TeamError> {
        Ok((self.callback)(request).await)
    }
}

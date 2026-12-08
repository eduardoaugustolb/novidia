//! Guardas de segurança: políticas de allow/deny por ferramenta, caminho e
//! comando, avaliadas antes da execução de uma ferramenta.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::TeamError;
use crate::subagent::AgentId;

/// Efeito de uma política.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyEffect {
    /// Permite a operação.
    Allow,
    /// Bloqueia a operação.
    Deny,
}

/// Uma invocação de ferramenta submetida ao guarda.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ToolInvocation {
    /// Nome da ferramenta.
    pub tool: String,
    /// Argumentos da chamada.
    #[serde(default)]
    pub arguments: serde_json::Value,
    /// Caminho afetado, quando houver.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// Comando executado, quando houver.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Agente que pediu a operação.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentId>,
    /// Papel do agente que pediu a operação.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

impl ToolInvocation {
    /// Cria uma invocação de ferramenta.
    #[must_use]
    pub fn new(tool: impl Into<String>) -> Self {
        Self {
            tool: tool.into(),
            ..Self::default()
        }
    }

    /// Define os argumentos da chamada.
    #[must_use]
    pub fn with_arguments(mut self, arguments: serde_json::Value) -> Self {
        self.arguments = arguments;
        self
    }

    /// Define o caminho afetado.
    #[must_use]
    pub fn with_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.path = Some(path.into());
        self
    }

    /// Define o comando executado.
    #[must_use]
    pub fn with_command(mut self, command: impl Into<String>) -> Self {
        self.command = Some(command.into());
        self
    }

    /// Define o agente responsável.
    #[must_use]
    pub fn with_agent(mut self, agent: AgentId) -> Self {
        self.agent = Some(agent);
        self
    }

    /// Define o papel do agente responsável.
    #[must_use]
    pub fn with_role(mut self, role: impl Into<String>) -> Self {
        self.role = Some(role.into());
        self
    }
}

/// Uma política do guarda.
///
/// Cada dimensão declarada (`tools`, `paths`, `commands`, `agents`, `roles`) é
/// verificada com padrões globais; dimensões não declaradas não restringem a
/// política. Todas as dimensões declaradas precisam casar.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GuardPolicy {
    /// Identificador da política.
    pub id: String,
    /// Efeito aplicado quando a política casa.
    pub effect: PolicyEffect,
    /// Padrões de nome de ferramenta.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
    /// Padrões de caminho.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
    /// Padrões de comando.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commands: Option<Vec<String>>,
    /// Padrões de identificador de agente.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents: Option<Vec<String>>,
    /// Padrões de papel de agente.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roles: Option<Vec<String>>,
    /// Motivo exibido quando a política bloqueia.
    #[serde(default)]
    pub reason: String,
}

impl GuardPolicy {
    /// Cria uma política com efeito e motivo.
    #[must_use]
    pub fn new(id: impl Into<String>, effect: PolicyEffect, reason: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            effect,
            tools: None,
            paths: None,
            commands: None,
            agents: None,
            roles: None,
            reason: reason.into(),
        }
    }

    /// Política que bloqueia ferramentas com os padrões informados.
    #[must_use]
    pub fn deny_tools(
        id: impl Into<String>,
        patterns: Vec<String>,
        reason: impl Into<String>,
    ) -> Self {
        let mut policy = Self::new(id, PolicyEffect::Deny, reason);
        policy.tools = Some(patterns);
        policy
    }

    /// Política que permite ferramentas com os padrões informados.
    #[must_use]
    pub fn allow_tools(
        id: impl Into<String>,
        patterns: Vec<String>,
        reason: impl Into<String>,
    ) -> Self {
        let mut policy = Self::new(id, PolicyEffect::Allow, reason);
        policy.tools = Some(patterns);
        policy
    }

    /// Política que bloqueia caminhos com os padrões informados.
    #[must_use]
    pub fn deny_paths(
        id: impl Into<String>,
        patterns: Vec<String>,
        reason: impl Into<String>,
    ) -> Self {
        let mut policy = Self::new(id, PolicyEffect::Deny, reason);
        policy.paths = Some(patterns);
        policy
    }

    /// Política que bloqueia comandos com os padrões informados.
    #[must_use]
    pub fn deny_commands(
        id: impl Into<String>,
        patterns: Vec<String>,
        reason: impl Into<String>,
    ) -> Self {
        let mut policy = Self::new(id, PolicyEffect::Deny, reason);
        policy.commands = Some(patterns);
        policy
    }

    /// Restringe a política a um conjunto de agentes.
    #[must_use]
    pub fn for_agents(mut self, patterns: Vec<String>) -> Self {
        self.agents = Some(patterns);
        self
    }

    /// Restringe a política a um conjunto de papéis.
    #[must_use]
    pub fn for_roles(mut self, patterns: Vec<String>) -> Self {
        self.roles = Some(patterns);
        self
    }

    /// Verifica se a política casa com a invocação.
    #[must_use]
    pub fn matches(&self, invocation: &ToolInvocation) -> bool {
        if let Some(patterns) = &self.tools {
            if !matches_any(patterns, &invocation.tool) {
                return false;
            }
        }
        if let Some(patterns) = &self.paths {
            let Some(path) = &invocation.path else {
                return false;
            };
            if !matches_path(patterns, path) {
                return false;
            }
        }
        if let Some(patterns) = &self.commands {
            let Some(command) = &invocation.command else {
                return false;
            };
            if !matches_any(patterns, command) {
                return false;
            }
        }
        if let Some(patterns) = &self.agents {
            let Some(agent) = &invocation.agent else {
                return false;
            };
            if !matches_any(patterns, agent.as_str()) {
                return false;
            }
        }
        if let Some(patterns) = &self.roles {
            let Some(role) = &invocation.role else {
                return false;
            };
            if !matches_any(patterns, role) {
                return false;
            }
        }
        true
    }
}

/// Decisão do guarda.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum GuardDecision {
    /// Operação permitida.
    Allow {
        /// Política que originou a permissão, quando houver.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        matched_policy: Option<String>,
    },
    /// Operação bloqueada.
    Deny {
        /// Motivo do bloqueio.
        reason: String,
        /// Política que originou o bloqueio, quando houver.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        matched_policy: Option<String>,
    },
}

impl GuardDecision {
    /// Informa se a operação foi permitida.
    #[must_use]
    pub fn is_allowed(&self) -> bool {
        matches!(self, GuardDecision::Allow { .. })
    }

    /// Motivo do bloqueio, quando houver.
    #[must_use]
    pub fn reason(&self) -> Option<&str> {
        match self {
            GuardDecision::Deny { reason, .. } => Some(reason),
            GuardDecision::Allow { .. } => None,
        }
    }

    /// Converte a decisão em erro quando bloqueada.
    pub fn into_result(self) -> Result<(), TeamError> {
        match self {
            GuardDecision::Allow { .. } => Ok(()),
            GuardDecision::Deny { reason, .. } => Err(TeamError::PolicyDenied(reason)),
        }
    }
}

/// Conjunto de políticas avaliadas antes da execução de uma ferramenta.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Guard {
    /// Políticas, avaliadas em ordem.
    pub policies: Vec<GuardPolicy>,
    /// Efeito aplicado quando nenhuma política casa.
    pub default_effect: PolicyEffect,
    /// Motivo usado quando o efeito padrão bloqueia.
    pub default_reason: String,
}

impl Default for Guard {
    fn default() -> Self {
        Self {
            policies: Vec::new(),
            default_effect: PolicyEffect::Allow,
            default_reason: "nenhuma política bloqueia a operação".to_string(),
        }
    }
}

impl Guard {
    /// Cria um guarda que permite por padrão.
    #[must_use]
    pub fn new(policies: Vec<GuardPolicy>) -> Self {
        Self {
            policies,
            default_effect: PolicyEffect::Allow,
            default_reason: "nenhuma política bloqueia a operação".to_string(),
        }
    }

    /// Cria um guarda que bloqueia por padrão (falha fechada).
    #[must_use]
    pub fn deny_by_default(policies: Vec<GuardPolicy>) -> Self {
        Self {
            policies,
            default_effect: PolicyEffect::Deny,
            default_reason: "nenhuma política autoriza a operação".to_string(),
        }
    }

    /// Acrescenta uma política.
    pub fn push_policy(&mut self, policy: GuardPolicy) -> &mut Self {
        self.policies.push(policy);
        self
    }

    /// Avalia a invocação e devolve a decisão.
    ///
    /// A primeira política que casa decide; políticas posteriores não são
    /// consultadas.
    #[must_use]
    pub fn evaluate(&self, invocation: &ToolInvocation) -> GuardDecision {
        for policy in &self.policies {
            if policy.matches(invocation) {
                return match policy.effect {
                    PolicyEffect::Allow => GuardDecision::Allow {
                        matched_policy: Some(policy.id.clone()),
                    },
                    PolicyEffect::Deny => GuardDecision::Deny {
                        reason: policy.reason.clone(),
                        matched_policy: Some(policy.id.clone()),
                    },
                };
            }
        }
        match self.default_effect {
            PolicyEffect::Allow => GuardDecision::Allow {
                matched_policy: None,
            },
            PolicyEffect::Deny => GuardDecision::Deny {
                reason: self.default_reason.clone(),
                matched_policy: None,
            },
        }
    }

    /// Avalia a invocação e falha se a operação for bloqueada.
    pub fn check(&self, invocation: &ToolInvocation) -> Result<GuardDecision, TeamError> {
        let decision = self.evaluate(invocation);
        match &decision {
            GuardDecision::Allow { .. } => Ok(decision),
            GuardDecision::Deny { reason, .. } => Err(TeamError::PolicyDenied(reason.clone())),
        }
    }
}

/// Casa um valor com uma lista de padrões globais.
#[must_use]
pub fn matches_any(patterns: &[String], value: &str) -> bool {
    patterns.iter().any(|pattern| glob_match(pattern, value))
}

/// Casa um caminho com uma lista de padrões globais.
///
/// O caminho é normalizado com `/` e avaliado também como relativo, para que
/// padrões como `src/**` casem com caminhos absolutos sob o diretório
/// atual.
#[must_use]
pub fn matches_path(patterns: &[String], path: &Path) -> bool {
    let raw = path.to_string_lossy().replace('\\', "/");
    let relative = raw
        .strip_prefix("./")
        .map(str::to_string)
        .unwrap_or_else(|| raw.clone());
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    patterns.iter().any(|pattern| {
        let pattern = pattern.replace('\\', "/");
        glob_match(&pattern, &raw)
            || glob_match(&pattern, &relative)
            || (!pattern.contains('/') && glob_match(&pattern, &file_name))
    })
}

/// Casa um texto com um padrão global.
///
/// `*` casa qualquer sequência de caracteres, `?` casa exatamente um
/// caractere.
#[must_use]
pub fn glob_match(pattern: &str, value: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let value: Vec<char> = value.chars().collect();
    glob_match_at(&pattern, 0, &value, 0)
}

fn glob_match_at(pattern: &[char], mut p: usize, value: &[char], mut v: usize) -> bool {
    while p < pattern.len() {
        match pattern[p] {
            '*' => {
                // Consome asteriscos consecutivos.
                while p < pattern.len() && pattern[p] == '*' {
                    p += 1;
                }
                if p == pattern.len() {
                    return true;
                }
                for skip in v..=value.len() {
                    if glob_match_at(pattern, p, value, skip) {
                        return true;
                    }
                }
                return false;
            }
            '?' => {
                if v >= value.len() {
                    return false;
                }
                p += 1;
                v += 1;
            }
            literal => {
                if v >= value.len() || value[v] != literal {
                    return false;
                }
                p += 1;
                v += 1;
            }
        }
    }
    v == value.len()
}

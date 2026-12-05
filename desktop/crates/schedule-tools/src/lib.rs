//! `novidia-schedule-tools`: tools de agendamento do harness sobre o
//! `Scheduler` do `novidia-team`.
//!
//! O crate porta o plugin `tool-schedule` do harness original (TypeScript),
//! que expõe `schedule_create`, `schedule_list`, `schedule_view` e
//! `schedule_edit` a partir de um serviço de agendamento do host. Aqui o
//! serviço é o trait [`ScheduleService`], e a implementação de produção
//! [`TeamScheduleService`] fala com o `Scheduler` do `novidia-team`, e os
//! testes usam implementações em memória.
//!
//! # Integração pelo `novidia-runtime`
//!
//! O runtime monta o agendador do `novidia-team`, cria o serviço e registra
//! as tools no `ToolRegistry` da sessão:
//!
//! ```no_run
//! use std::sync::Arc;
//! use novidia_agent::ToolRegistry;
//! use novidia_schedule_tools::{ScheduleTools, TeamScheduleService};
//! use novidia_team::schedule::Scheduler;
//!
//! let scheduler = Arc::new(Scheduler::new());
//! let service = Arc::new(TeamScheduleService::new(scheduler.clone()));
//! let tools = ScheduleTools::new(service);
//!
//! let registry = ToolRegistry::new();
//! let registered = tools.register_tools(&registry)?;
//! assert_eq!(registered, 7);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! O runtime que entrega as execuções ao agente deve informar o executor
//! (`ScheduleJob`) com [`TeamScheduleService::with_job`], habilitando a tool
//! `schedule_run_now` e o laço contínuo do agendador.
//!
//! # Desvios do harness original
//!
//! O plugin `tool-schedule` original trabalha sobre RRULE e sobre um destino
//! de entrega (`this_session`, `new_once`, `new`). O crate `novidia-team`
//! expõe outro vocabulário de regras — `at`, `after`, `every` e `cron` — e o
//! `Scheduler` não modela destino de entrega nem histórico de entrega. Por
//! isso a portagem:
//!
//! - usa [`novidia_team::schedule::ScheduleRule`] como vocabulário de
//!   regras, expondo `kind` e o parâmetro próprio da regra no JSON;
//! - não expõe o destino de entrega: o `Scheduler` entrega a tarefa ao job
//!   registrado pelo runtime, que decide a sessão de destino;
//! - usa o histórico de execuções do `Scheduler` (com `ScheduleRunStatus`)
//!   como histórico das tasks, no lugar do histórico de entrega do original;
//! - acrescenta `schedule_cancel`, `schedule_run_now` e `schedule_history`,
//!   que correspondem às operações de remover, executar agora e consultar o
//!   histórico oferecidas pelo serviço de agendamento do original.

#![forbid(unsafe_code)]

mod error;
mod model;
mod service;
mod tools;

use std::sync::{Arc, Mutex};

use novidia_agent::{Registration, ToolRegistry, ToolRegistryError};
use serde_json::{Value, json};

use crate::tools::ScheduleTool;

/// Erros públicos do crate.
pub use crate::error::{ScheduleServiceError, ScheduleToolError};
pub use crate::model::{
    RuleKind, RuleView, SchedulePage, ScheduleRunView, ScheduleStatus, ScheduleView,
};
pub use crate::service::{
    CreateScheduleRequest, DEFAULT_LIST_LIMIT, EditOutcome, EditScheduleRequest, ListScheduleQuery,
    MAX_LIST_LIMIT, MAX_TITLE_LENGTH, MIN_EVERY_INTERVAL_SECONDS, SchedulePatch, ScheduleService,
    TeamScheduleService,
};
pub use crate::tools::TOOL_NAMES;

/// Conjunto de tools de agendamento pronto para registro.
///
/// A implementação do serviço é injetada, de modo que produção e teste
/// compartilhem exatamente o mesmo código de tool.
pub struct ScheduleTools {
    service: Arc<dyn ScheduleService>,
    registrations: Mutex<Vec<Registration>>,
}

impl ScheduleTools {
    /// Cria o conjunto de tools sobre um serviço de agendamento.
    #[must_use]
    pub fn new(service: Arc<dyn ScheduleService>) -> Self {
        Self {
            service,
            registrations: Mutex::new(Vec::new()),
        }
    }

    /// Cria o conjunto de tools sobre o `Scheduler` do `novidia-team`.
    #[must_use]
    pub fn with_scheduler(scheduler: Arc<novidia_team::schedule::Scheduler>) -> Self {
        Self::new(Arc::new(TeamScheduleService::new(scheduler)))
    }

    /// Registra as tools de agendamento no registro informado.
    ///
    /// Devolve a quantidade de tools registradas. Cada registro fica sob
    /// controle deste valor, que pode desregistrá-las com
    /// [`ScheduleTools::unregister`].
    pub fn register_tools(&self, registry: &ToolRegistry) -> Result<usize, ScheduleToolError> {
        let mut registrations = Vec::new();
        for (name, description, schema) in tool_definitions() {
            let tool = ScheduleTool::new(Arc::clone(&self.service), name, description, schema);
            let registration =
                registry
                    .register(Arc::new(tool))
                    .map_err(|error: ToolRegistryError| ScheduleToolError::Registration {
                        name: name.to_owned(),
                        reason: error.to_string(),
                    })?;
            registrations.push(registration);
        }
        let count = registrations.len();
        self.extend(registrations);
        Ok(count)
    }

    /// Remove as tools registradas por este valor do registro.
    ///
    /// Devolve a quantidade de tools removidas.
    pub fn unregister(&self) -> usize {
        let mut registrations = self
            .registrations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut removed = 0;
        for registration in registrations.drain(..) {
            if registration.unregister() {
                removed += 1;
            }
        }
        removed
    }

    fn extend(&self, new_registrations: Vec<Registration>) {
        let mut guard = self
            .registrations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.extend(new_registrations);
    }
}

/// Nome, descrição e schema de cada tool de agendamento.
fn tool_definitions() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "schedule_create",
            "Cria uma tarefa agendada. A instrução em prompt é entregue ao agente em cada ocorrência da regra.",
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["title", "prompt", "kind"],
                "properties": {
                    "title": {
                        "type": "string",
                        "description": "Nome da tarefa, com no máximo 120 caracteres, no idioma do usuário.",
                    },
                    "prompt": {
                        "type": "string",
                        "description": "Instrução entregue ao agente a cada ocorrência.",
                    },
                    "kind": {
                        "type": "string",
                        "enum": ["at", "after", "every", "cron"],
                        "description": "Tipo da regra de recorrência.",
                    },
                    "at": {
                        "type": "string",
                        "description": "Instante único em RFC 3339 (UTC), usado quando kind é at.",
                    },
                    "after_seconds": {
                        "type": "integer",
                        "description": "Atraso em segundos, usado quando kind é after.",
                    },
                    "every_seconds": {
                        "type": "integer",
                        "minimum": 60,
                        "description": "Intervalo em segundos, usado quando kind é every.",
                    },
                    "expression": {
                        "type": "string",
                        "description": "Expressão cron de cinco campos (UTC), usada quando kind é cron.",
                    },
                },
            }),
        ),
        (
            "schedule_list",
            "Lista as tarefas agendadas, incluindo as criadas por outras sessões. Tarefas ativas vêm primeiro.",
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "status": {
                        "type": "string",
                        "enum": ["active", "paused", "ended"],
                        "description": "Filtro opcional por situação da tarefa.",
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 500,
                        "description": "Tamanho da página; padrão 100.",
                    },
                    "offset": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Quantidade de tarefas ignoradas antes da página; padrão 0.",
                    },
                },
            }),
        ),
        (
            "schedule_view",
            "Mostra uma tarefa agendada pelo identificador.",
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["id"],
                "properties": {
                    "id": { "type": "string", "description": "Identificador da tarefa." },
                },
            }),
        ),
        (
            "schedule_edit",
            "Atualiza, pausa, retoma ou remove uma tarefa agendada pelo identificador.",
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["id", "action"],
                "properties": {
                    "id": { "type": "string", "description": "Identificador da tarefa." },
                    "action": {
                        "type": "string",
                        "enum": ["update", "delete"],
                        "description": "update aplica os campos informados; delete remove a tarefa.",
                    },
                    "title": { "type": "string", "description": "Novo nome da tarefa." },
                    "prompt": {
                        "type": "string",
                        "description": "Nova instrução entregue a cada ocorrência.",
                    },
                    "kind": {
                        "type": "string",
                        "enum": ["at", "after", "every", "cron"],
                        "description": "Nova regra de recorrência.",
                    },
                    "at": {
                        "type": "string",
                        "description": "Instante único em RFC 3339 (UTC), usado quando kind é at.",
                    },
                    "after_seconds": {
                        "type": "integer",
                        "description": "Atraso em segundos, usado quando kind é after.",
                    },
                    "every_seconds": {
                        "type": "integer",
                        "minimum": 60,
                        "description": "Intervalo em segundos, usado quando kind é every.",
                    },
                    "expression": {
                        "type": "string",
                        "description": "Expressão cron de cinco campos (UTC), usada quando kind é cron.",
                    },
                    "active": {
                        "type": "boolean",
                        "description": "false pausa a tarefa; true retoma a tarefa quando ela possui ocorrência futura.",
                    },
                },
            }),
        ),
        (
            "schedule_cancel",
            "Cancela e remove uma tarefa agendada pelo identificador.",
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["id"],
                "properties": {
                    "id": { "type": "string", "description": "Identificador da tarefa." },
                },
            }),
        ),
        (
            "schedule_run_now",
            "Executa imediatamente uma tarefa agendada e devolve o resultado da execução.",
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["id"],
                "properties": {
                    "id": { "type": "string", "description": "Identificador da tarefa." },
                },
            }),
        ),
        (
            "schedule_history",
            "Mostra o histórico de execuções das tarefas agendadas, do mais recente para o mais antigo.",
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "id": {
                        "type": "string",
                        "description": "Identificador opcional de uma tarefa; sem ele, mostra todas.",
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 500,
                        "description": "Quantidade máxima de execuções; padrão 50.",
                    },
                },
            }),
        ),
    ]
}

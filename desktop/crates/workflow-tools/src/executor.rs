//! Seam de execução: o runtime pluga o executor real que roda o script.

use async_trait::async_trait;

use crate::error::WorkflowError;
use crate::types::{WorkflowOutcome, WorkflowRequest};

/// Canal de progresso ao vivo de uma execução.
///
/// O runtime implementa este trait para publicar fases e narração do script
/// na sessão do agente, como o harness original fazia com os eventos
/// `workflow/phase` e `workflow/log`.
#[async_trait]
pub trait WorkflowProgressSink: Send + Sync + std::fmt::Debug {
    /// O script entrou em uma fase.
    async fn phase(&self, title: &str);
    /// O script narrou um progresso.
    async fn log(&self, message: &str);
}

/// Executa o script de orquestração de um workflow.
///
/// A tool `workflow` não sabe como o script roda: ela valida a chamada,
/// forwards o pedido ao executor e formata o resultado. O runtime pluga
/// aqui o executor real (por exemplo, [`crate::team_executor::TeamWorkflowExecutor`],
/// que roda o grafo de etapas do `novidia-team`).
#[async_trait]
pub trait WorkflowExecutor: Send + Sync {
    /// Contrato do dialeto de script aceito, mostrado ao modelo na descrição
    /// da tool.
    fn script_contract(&self) -> &str;

    /// Executa o script e devolve o resultado estruturado.
    ///
    /// A falha é sempre um [`WorkflowError`]: um script que termina com erro
    /// vira uma falha com código, nunca um resultado parcial.
    async fn execute(&self, request: WorkflowRequest) -> Result<WorkflowOutcome, WorkflowError>;
}

/// Canal de progresso que descarta tudo.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopProgressSink;

#[async_trait]
impl WorkflowProgressSink for NoopProgressSink {
    async fn phase(&self, _title: &str) {}
    async fn log(&self, _message: &str) {}
}

//! Contrato de execução de um subagente (provider e execução).

use async_trait::async_trait;

use crate::error::SubagentError;
use crate::types::{SubagentResult, SubagentStatus};

/// Pedido de criação de um filho entregue a um provider.
#[derive(Debug, Clone)]
pub struct SubagentStartRequest {
    /// Identificador reservado pelo manager para o filho.
    pub child_id: String,
    /// Identificador do pai que delegou.
    pub parent_id: String,
    /// Tarefa inicial; `None` deixa o filho ocioso à espera de mensagens.
    pub task: Option<String>,
    /// Rótulo curto da tarefa.
    pub label: String,
    /// Profundidade do filho (1 para filhos diretos).
    pub depth: usize,
    /// Modelo pedido para o filho.
    pub model: Option<String>,
}

/// Execução de um filho, controlada pelo manager.
///
/// O provider entrega o handle já publicado: a partir daí o manager é dono
/// do cancelamento, do envio de mensagens e da coleta do resultado.
#[async_trait]
pub trait SubagentExecution: Send + Sync {
    /// Estado observado sem consumir o resultado que o pai aguarda.
    fn status(&self) -> Option<SubagentStatus> {
        None
    }

    /// Atividade recente para a interface do usuário.
    fn activity(&self) -> String {
        String::new()
    }

    /// Aguarda o resultado do próximo turno concluído do filho.
    async fn wait_turn(&self) -> Result<SubagentResult, SubagentError>;

    /// Interrompe o turno corrente do filho.
    async fn interrupt(&self) -> Result<(), SubagentError>;

    /// Envia uma mensagem de continuação para o filho.
    async fn send_message(&self, text: &str) -> Result<(), SubagentError>;
}

/// Provider de execução de subagentes.
///
/// Um provider é registrado no manager sob o nome devolvido por
/// [`SubagentProvider::name`]. O manager resolve a profundidade, reserva o
/// nome do filho e só então chama [`SubagentProvider::start`].
#[async_trait]
pub trait SubagentProvider: Send + Sync {
    /// Nome de registro do provider (`spawn`, `sdk`, `acp`, ...).
    fn name(&self) -> &str;

    /// Whether the child sees the parent's completed-turn prefix.
    fn inherits_parent_context(&self) -> bool {
        false
    }

    /// Starts one child execution and returns its owned handle.
    async fn start(
        &self,
        request: SubagentStartRequest,
    ) -> Result<Box<dyn SubagentExecution>, SubagentError>;
}

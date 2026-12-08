//! `novidia-workflow-tools`: a tool `workflow` do NOVIDIA Harness.
//!
//! O agente escreve um script de orquestração; o harness executa o script
//! para fans out de trabalho em fases e subagentes e devolve um resultado
//! estruturado. Este crate porta a tool `workflow` do harness original
//! (pacote `tool-workflow` sobre a seam `workflow`).
//!
//! # O que o crate owns
//!
//! - o contrato com o modelo: nome da tool, descrição, schema dos
//!   argumentos e validação do bloco `meta`;
//! - o teto de caracteres do resultado renderizado (`max_result_chars`);
//! - a execução em background (`run_in_background`) e o cancelamento;
//! - a formatação do resultado estruturado entregue ao modelo.
//!
//! # O que o crate NÃO owns
//!
//! A execução do script em si. O runtime pluga um [`WorkflowExecutor`], que
//! roda o script e devolve o [`WorkflowOutcome`]. O crate traz um executor
//! pronto, [`TeamWorkflowExecutor`], que traduz o script em um grafo de
//! etapas do `novidia-team`; o runtime também pode plugar o seu (por
//! exemplo, um executor JavaScript, se o harness passar a embutir um
//! runtime JS).
//!
//! O executor é o dono da limpeza: a tool só encaminha o cancelamento (pelo
//! `CancellationToken` do pedido e pelo token do chamador) e não publica
//! meio resultado de uma execução que falhou.
//!
//! # Como o `novidia-runtime` liga este crate
//!
//! ```no_run
//! use std::sync::Arc;
//!
//! use novidia_agent::ToolRegistry;
//! use novidia_workflow_tools::{TeamWorkflowExecutor, WorkflowTool, WorkflowToolConfig};
//!
//! # async fn example(
//! #     steps: Arc<dyn novidia_team::WorkflowExecutor>,
//! #     registry: ToolRegistry,
//! # ) -> Result<(), Box<dyn std::error::Error>> {
//! // 1. O runtime decide quem executa o script.
//! let executor = Arc::new(TeamWorkflowExecutor::new(steps));
//!
//! // 2. A tool é criada com a configuração de composição.
//! let tool = WorkflowTool::with_config(
//!     executor,
//!     WorkflowToolConfig::default()
//!         .with_tool_name("workflow")
//!         .with_max_result_chars(50_000)
//!         .with_run_in_background(true),
//! );
//!
//! // 3. A tool entra no registro do agente.
//! let registered = tool.register_tools(&registry)?;
//! assert_eq!(registered, 1);
//! # Ok(())
//! # }
//! ```
//!
//! Para execuções em background, o runtime deve ligar o `run_id` devolvido
//! pela tool ao seu próprio registro de jobs: a tool mantém o estado da
//! execução em [`WorkflowTool::background_status`] e permite o cancelamento
//! por [`WorkflowTool::cancel_background`]. O cancelamento do passo chamador
//! chega ao executor pelo `CancellationToken` do
//! [`novidia_agent::ToolContext`].
//!
//! # Desvios do harness original
//!
//! - O script original é JavaScript, executado em um processo Node confinado.
//!   O harness Rust não embute um runtime JS, então o dialeto do script
//!   pertence ao executor plugado: o executor padrão deste crate lê um
//!   documento JSON (fases e etapas) e o executa no grafo do `novidia-team`.
//! - O original registra a execução na sessão do agente chamador
//!   (`tool-workflow/run-start`, `.../agent-start`, `.../run-end`). Aqui a
//!   gravação fica a cargo do runtime, que possui a sessão.
//! - O original devolve um `jobId` do registro de jobs e entrega o valor no
//!   aviso de conclusão do job. Aqui a tool devolve um `runId` e mantém o
//!   estado da execução, para o runtime fazer a ponte com os jobs.

#![warn(missing_docs)]

mod error;
mod executor;
mod team_executor;
mod tool;
mod types;

pub use error::{WorkflowError, WorkflowErrorCode};
pub use executor::{NoopProgressSink, WorkflowExecutor, WorkflowProgressSink};
pub use team_executor::{SubagentWorkflowExecutor, TEAM_SCRIPT_CONTRACT, TeamWorkflowExecutor};
pub use tool::{BackgroundStatus, WorkflowTool, WorkflowToolConfig};
pub use types::{
    PhaseOutcome, PhaseStatus, StepOutcome, StepStatus, WorkflowMeta, WorkflowOutcome,
    WorkflowPhase, WorkflowRequest,
};

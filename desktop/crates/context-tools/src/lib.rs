//! `novidia-context-tools` — contexto de tempo e instruções de workspace do
//! NOVIDIA Harness.
//!
//! Este crate porta dois plugins do harness original (TypeScript):
//!
//! - `time-context`: injeta no prompt a leitura do relógio (data/hora atual,
//!   fuso horário em uso e tempo decorrido desde o início da sessão);
//! - `agent-instructions`: lê `AGENTS.md`, `CLAUDE.md` e variantes locais
//!   (`AGENTS.local.md`, `CLAUDE.local.md`) ao longo da árvore do workspace e
//!   injeta essas instruções no prompt do modelo.
//!
//! ## Integração com o `novidia-runtime`
//!
//! O runtime cria um [`ContextRuntime`] por sessão (ou por workspace) e o usa
//! em dois pontos:
//!
//! 1. ao montar o prompt de sistema, chamando
//!    [`ContextRuntime::build_system_context`] (ou, separadamente,
//!    [`ContextRuntime::time_context`] e
//!    [`ContextRuntime::agent_instructions`]) e convertendo os blocos
//!    resultantes em itens do `novidia-team` com
//!    [`ContextBlock::into_context_item`];
//! 2. antes de cada requisição ao modelo, chamando
//!    [`ContextRuntime::time_context`] novamente, para que a leitura do
//!    relógio fique atualizada sem re-ler o disco.
//!
//! Exemplo de integração:
//!
//! ```no_run
//! # use std::path::PathBuf;
//! # use novidia_context_tools::ContextRuntime;
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let runtime = ContextRuntime::new(PathBuf::from("/workspace/projeto"));
//! let blocks = runtime.build_system_context().await?;
//! for block in blocks {
//!     let item = block.into_context_item();
//!     println!("{}", item.content);
//! }
//! # Ok(())
//! # }
//! ```
//!
//! O crate não depende do `novidia-runtime` (que o usa), apenas de
//! `novidia-agent` (tipos de mensagem) e `novidia-team` (montagem de
//! contexto), o que mantém a direção de dependência correta.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use chrono::{DateTime, Local, Offset};
use novidia_team::context::{ContextBuilder, ContextItem};

pub mod block;
pub mod error;
pub mod instructions;
pub mod time;

pub use block::ContextBlock;
pub use error::ContextError;
pub use instructions::{
    InstructionConfig, LoadedInstruction, ancestor_chain, apply_budget, find_project_root,
    load_instructions,
};
pub use time::{TimeContextConfig, format_duration, format_timestamp};

/// Superfície assíncrona de contexto que o `novidia-runtime` pode consumir.
///
/// O runtime registra uma implementação própria (ou a fornecida por este
/// crate) e a chama ao montar o prompt, sem conhecer o crate concreto.
#[async_trait]
pub trait ContextInjector: Send + Sync {
    /// Monta os blocos de contexto de sistema (tempo + instruções do workspace).
    async fn system_context(&self) -> Result<Vec<ContextBlock>, ContextError>;
}

/// Coleta o contexto de tempo e as instruções de workspace de um workspace.
#[derive(Clone, Debug)]
pub struct ContextRuntime {
    workspace: PathBuf,
    time_config: TimeContextConfig,
    instruction_config: InstructionConfig,
    session_started_at: DateTime<Local>,
}

impl ContextRuntime {
    /// Cria um runtime para o workspace informado.
    ///
    /// O instante de início da sessão é o momento atual; use
    /// [`ContextRuntime::with_session_started_at`] para fixá-lo (testes ou
    /// retomada de sessão).
    #[must_use]
    pub fn new(workspace: impl Into<PathBuf>) -> Self {
        Self {
            workspace: workspace.into(),
            time_config: TimeContextConfig::default(),
            instruction_config: InstructionConfig::default(),
            session_started_at: Local::now(),
        }
    }

    /// Substitui a configuração do contexto de tempo.
    #[must_use]
    pub fn with_time_config(mut self, config: TimeContextConfig) -> Self {
        self.time_config = config;
        self
    }

    /// Substitui a configuração da descoberta de instruções.
    #[must_use]
    pub fn with_instruction_config(mut self, config: InstructionConfig) -> Self {
        self.instruction_config = config;
        self
    }

    /// Fixa o instante de início da sessão.
    #[must_use]
    pub fn with_session_started_at(mut self, started_at: DateTime<Local>) -> Self {
        self.session_started_at = started_at;
        self
    }

    /// Workspace carregado por este runtime.
    #[must_use]
    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    /// Instante de início da sessão.
    #[must_use]
    pub fn session_started_at(&self) -> DateTime<Local> {
        self.session_started_at
    }

    /// Monta o bloco de contexto de tempo para o instante informado.
    ///
    /// O bloco carrega a data/hora atual, o fuso em uso e a duração da
    /// sessão. O fuso é o rótulo IANA configurado, quando existe; caso
    /// contrário, é derivado de `/etc/localtime` e, em último caso, do
    /// deslocamento UTC.
    pub async fn time_context(&self, now: DateTime<Local>) -> ContextBlock {
        let zone = match self.time_config.time_zone.clone() {
            Some(zone) => zone,
            None => time::detect_local_zone()
                .await
                .unwrap_or_else(|| "UTC".to_owned()),
        };
        let offset = now.offset().fix().local_minus_utc();
        let elapsed = now.signed_duration_since(self.session_started_at);
        let duration = format_duration(elapsed);

        let content = format!(
            "Time sampled while preparing the current request: {}\n\
             Time zone: UTC{}\n\
             Elapsed since session start: {}.",
            format_timestamp(now, &zone),
            time::format_offset(offset),
            duration
        );

        ContextBlock::new(novidia_team::context::ContextItemKind::Other, content)
            .with_label("time-context")
            .with_metadata(serde_json::json!({
                "timestamp": now.to_rfc3339(),
                "time_zone": zone,
                "utc_offset_seconds": offset,
                "session_duration_seconds": elapsed.num_seconds().max(0),
            }))
    }

    /// Carrega as instruções do workspace e as converte em blocos de contexto.
    ///
    /// Cada arquivo carregado vira um bloco próprio
    /// ([`ContextItemKind::ProjectInstruction`]), do arquivo mais amplo para o
    /// mais específico. Um workspace sem arquivos de instrução produz uma lista
    /// vazia — não é um erro.
    pub async fn agent_instructions(&self) -> Result<Vec<ContextBlock>, ContextError> {
        let loaded = load_instructions(&self.workspace, &self.instruction_config).await?;
        let budgeted = apply_budget(loaded, self.instruction_config.max_total_bytes);

        Ok(budgeted
            .into_iter()
            .map(|instruction| {
                let content = format!(
                    "Instructions from: {}\n\n{}",
                    instruction.display_path, instruction.content
                );
                ContextBlock::new(
                    novidia_team::context::ContextItemKind::ProjectInstruction,
                    content,
                )
                .with_label(format!("instructions:{}", instruction.display_path))
                .with_metadata(serde_json::json!({
                    "path": instruction.path.to_string_lossy(),
                    "display_path": instruction.display_path,
                    "truncated": instruction.truncated,
                }))
            })
            .collect())
    }

    /// Junta o contexto de tempo e as instruções do workspace.
    ///
    /// O contexto de tempo vem primeiro; depois, um bloco por arquivo de
    /// instrução. É a entrada recomendada para a montagem do prompt do modelo.
    pub async fn build_system_context(&self) -> Result<Vec<ContextBlock>, ContextError> {
        let mut blocks = vec![self.time_context(Local::now()).await];
        blocks.extend(self.agent_instructions().await?);
        Ok(blocks)
    }

    /// Junta os blocos em um [`ContextBuilder`] do `novidia-team`.
    ///
    /// O bloco de tempo entra como item comum; as instruções entram como
    /// `ProjectInstruction`, que o `ContextBuilder` preserva por prioridade.
    #[must_use]
    pub fn blocks_into_builder(blocks: Vec<ContextBlock>, max_tokens: usize) -> ContextBuilder {
        let mut builder = ContextBuilder::new(max_tokens);
        for block in blocks {
            builder = builder.with_item(block.into_context_item());
        }
        builder
    }

    /// Converte os blocos diretamente em itens do `novidia-team`.
    #[must_use]
    pub fn blocks_into_items(blocks: Vec<ContextBlock>) -> Vec<ContextItem> {
        blocks
            .into_iter()
            .map(ContextBlock::into_context_item)
            .collect()
    }
}

#[async_trait]
impl ContextInjector for ContextRuntime {
    async fn system_context(&self) -> Result<Vec<ContextBlock>, ContextError> {
        self.build_system_context().await
    }
}

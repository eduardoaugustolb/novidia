//! Contexto do sistema injetado no prompt do agente.
//!
//! O crate `novidia-context-tools` monta os blocos de contexto (hora atual,
//! duração da sessão e arquivos de instrução do projeto, como `AGENTS.md`).
//! Este módulo liga esses blocos ao agent loop por meio de um
//! [`SessionSink`] que antecede o histórico real com as mensagens de sistema.

use std::{path::PathBuf, sync::Arc};

use async_trait::async_trait;
use chrono::Local;
use novidia_agent::session::{SessionError, SessionSink};
use novidia_agent::types::ChatMessage;
use novidia_context_tools::{ContextBlock, ContextRuntime};

/// Sink que injeta o contexto do sistema antes do histórico da sessão.
///
/// Para preservar o prefix cache do modelo (disciplina DSH), o prefixo de sistema
/// (`CODING_HARNESS_GUIDANCE` + instruções estáticas do projeto) permanece
/// imutável entre turnos, enquanto o contexto dinâmico de tempo é anexado no
/// sufixo da conversa como mensagem `<system-reminder>`.
pub struct ContextSessionSink {
    inner: Arc<dyn SessionSink>,
    context: Arc<ContextRuntime>,
    static_prefix: tokio::sync::OnceCell<Vec<ChatMessage>>,
    config_roots: Vec<PathBuf>,
    skill_catalog: Option<String>,
}

/// Diretriz concisa de engenharia (ACI / SWE-agent) para orientar modelos de
/// todos os portes no fluxo `buscar -> ler -> editar -> verificar`.
const CODING_HARNESS_GUIDANCE: &str = "\
Coding workflow & tool discipline:
1. Locate before reading: use `glob` or `list_directory` for paths and `search` for content. Use the names and parameters in the supplied tool schemas.
2. Read before editing: inspect the target region with `read_file` (use `offset`/`limit` on large files) and copy exact lines and indentation into `edit_file`.
3. Minimal, focused edits: prefer `edit_file` over overwriting whole files; keep unrelated code and comments intact.
4. Verify after changes: run the relevant tests, type-checker, or build with `run_command` after editing and report only observed results.
5. Recover cleanly: use the observed result to choose the next action. After a failure, change the inputs or approach based on the error. Recheck the same inputs only if relevant state changed or the failure was transient.
6. Finish when the requested outcome is evidenced. Continue through recoverable failures using available tools and permissions. If a requirement remains unresolved, report the specific blocker and the checks actually run.";

impl ContextSessionSink {
    pub fn new(inner: Arc<dyn SessionSink>, context: Arc<ContextRuntime>) -> Self {
        Self {
            inner,
            context,
            static_prefix: tokio::sync::OnceCell::new(),
            config_roots: Vec::new(),
            skill_catalog: None,
        }
    }

    pub(crate) fn with_config_roots(mut self, roots: Vec<PathBuf>) -> Self {
        self.config_roots = roots;
        self
    }

    pub(crate) fn with_skill_catalog(mut self, catalog: &novidia_skill::SkillCatalog) -> Self {
        let skills = crate::skills::model_skills(catalog);
        if !skills.is_empty() {
            self.skill_catalog = Some(novidia_skill::render_catalog_system_prompt(&skills));
        }
        self
    }

    /// Prefixo imutável do sistema (diretriz de engenharia + instruções do projeto),
    /// carregado uma vez por sessão para manter o prefix-cache estável.
    async fn system_messages(&self) -> Vec<ChatMessage> {
        self.static_prefix
            .get_or_init(|| async {
                let blocks = match self.context.agent_instructions().await {
                    Ok(blocks) => blocks,
                    Err(error) => {
                        tracing::warn!(%error, "não foi possível carregar instruções do projeto");
                        Vec::new()
                    }
                };
                let mut messages = vec![ChatMessage::system(CODING_HARNESS_GUIDANCE)];
                for root in &self.config_roots {
                    let runtime = ContextRuntime::new(root.clone()).with_instruction_config(
                        novidia_context_tools::InstructionConfig {
                            project_root_markers: Vec::new(),
                            max_total_bytes: 8192,
                            ..Default::default()
                        },
                    );
                    if let Ok(blocks) = runtime.agent_instructions().await {
                        messages.extend(blocks_to_messages(blocks));
                    }
                }
                messages.extend(
                    blocks
                        .into_iter()
                        .filter(|block| !block.content.trim().is_empty())
                        .map(|block| ChatMessage::system(block.content)),
                );
                if let Some(catalog) = &self.skill_catalog {
                    messages.push(ChatMessage::system(catalog.clone()));
                }
                messages
            })
            .await
            .clone()
    }
}

#[async_trait]
impl SessionSink for ContextSessionSink {
    async fn history(&self) -> Result<Vec<ChatMessage>, SessionError> {
        let mut history = self.inner.history().await?;
        let mut messages = self.system_messages().await;
        messages.append(&mut history);
        let time_block = self.context.time_context(Local::now()).await;
        if !time_block.content.trim().is_empty() {
            messages.push(time_block.into_chat_message());
        }
        Ok(messages)
    }

    async fn append(&self, message: ChatMessage) -> Result<(), SessionError> {
        self.inner.append(message).await
    }

    async fn replace_range(
        &self,
        range: std::ops::Range<usize>,
        messages: Vec<ChatMessage>,
    ) -> Result<(), SessionError> {
        self.inner.replace_range(range, messages).await
    }

    async fn emit(&self, event: novidia_agent::types::SessionEvent) -> Result<(), SessionError> {
        self.inner.emit(event).await
    }
}

/// Converte os blocos de contexto em mensagens de sistema.
pub fn blocks_to_messages(blocks: Vec<ContextBlock>) -> Vec<ChatMessage> {
    blocks
        .into_iter()
        .filter(|block| !block.content.trim().is_empty())
        .map(|block| ChatMessage::system(block.content))
        .collect()
}

/// Cria o contexto do sistema para o workspace da sessão.
pub fn context_runtime(workspace: &std::path::Path) -> Arc<ContextRuntime> {
    Arc::new(ContextRuntime::new(workspace.to_path_buf()).with_session_started_at(Local::now()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use novidia_agent::{CancellationToken, MemorySession, Tool, ToolContext};
    use novidia_skill::{SkillCatalog, SkillScope, parse_skill_str};
    use serde_json::json;

    #[tokio::test]
    async fn model_discovers_skills_before_loading_their_instructions() {
        let workspace = tempfile::tempdir().expect("workspace");
        let make_skill = |name: &str, disabled: bool| {
            parse_skill_str(
                &format!("---\nname: {name}\ndescription: Review changes\ndisable-model-invocation: {disabled}\n---\nDetailed review instructions."),
                workspace.path().join(name).join("SKILL.md"),
                SkillScope::Global,
            )
            .expect("skill")
        };
        let catalog = Arc::new(SkillCatalog::from_skills([
            make_skill("review", false),
            make_skill("manual-review", true),
        ]));
        let sink = ContextSessionSink::new(
            Arc::new(MemorySession::new()),
            context_runtime(workspace.path()),
        )
        .with_skill_catalog(&catalog);
        let history = sink.history().await.expect("history");
        let prompt = history
            .iter()
            .map(ChatMessage::text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(prompt.contains("- `review`: Review changes"));
        assert!(!prompt.contains("manual-review"));
        assert!(!prompt.contains("Detailed review instructions."));

        let tool = crate::skills::SkillTool::new(catalog);
        let context = || ToolContext::new("call", CancellationToken::new());
        let output = tool
            .execute(json!({"action": "load", "name": "review"}), context())
            .await
            .expect("load review");
        assert!(output.content.iter().any(|block| matches!(
            block, novidia_agent::ContentBlock::Text { text } if text.contains("Detailed review instructions.")
        )));
        assert!(
            tool.execute(
                json!({"action": "load", "name": "manual-review"}),
                context()
            )
            .await
            .is_err()
        );
    }
}

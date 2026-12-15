//! Adaptador que conecta o lembrete de repetição ao `ivvo-agent`.
//!
//! O `ivvo-runtime` pode usar [`ReminderTool`] para envolver as tools do
//! [`ivvo_agent::ToolRegistry`] e coletar o lembrete no metadata do
//! resultado, sem alterar o crate `ivvo-agent`.

use std::sync::Arc;

use async_trait::async_trait;
use ivvo_agent::ToolRegistry;
use ivvo_agent::tool::{Tool, ToolContext, ToolError, ToolOutput};
use serde_json::Value;
use tokio::sync::Mutex;

use crate::repeat::RepeatToolReminder;

/// Chave do metadata onde o lembrete é publicado.
pub const REMINDER_METADATA_KEY: &str = "repeat_tool_reminder";

/// Estado compartilhado entre as tools observadas.
pub type SharedReminder = Arc<Mutex<RepeatToolReminder>>;

/// Cria o estado compartilhado a partir de um guarda.
#[must_use]
pub fn shared(reminder: RepeatToolReminder) -> SharedReminder {
    Arc::new(Mutex::new(reminder))
}

/// Tool que delega a execução e publica o lembrete de repetição.
pub struct ReminderTool {
    inner: Arc<dyn Tool>,
    state: SharedReminder,
}

impl ReminderTool {
    /// Envolve uma tool com o observador de repetição.
    #[must_use]
    pub fn new(inner: Arc<dyn Tool>, state: SharedReminder) -> Self {
        Self { inner, state }
    }

    /// Estado compartilhado do observador.
    #[must_use]
    pub fn state(&self) -> SharedReminder {
        Arc::clone(&self.state)
    }
}

impl std::fmt::Debug for ReminderTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReminderTool")
            .field("inner", &self.inner.name())
            .finish()
    }
}

#[async_trait]
impl Tool for ReminderTool {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn description(&self) -> &str {
        self.inner.description()
    }

    fn parameters_schema(&self) -> Value {
        self.inner.parameters_schema()
    }

    fn requires_approval(&self) -> bool {
        self.inner.requires_approval()
    }

    async fn execute(
        &self,
        arguments: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let result = self.inner.execute(arguments.clone(), context).await;
        let succeeded = result.is_ok();
        let reminder = {
            let mut guard = self.state.lock().await;
            guard.observe_with_result(self.inner.name(), &arguments, succeeded)
        };
        let Some(reminder) = reminder else {
            return result;
        };
        match result {
            Ok(mut output) => {
                // O lembrete também vai como conteúdo visível ao modelo: apenas
                // metadata é ignorado pelos provedores na serialização da
                // próxima requisição, então o aviso nunca chegaria ao agente.
                output
                    .content
                    .push(ivvo_agent::types::ContentBlock::text(
                        reminder.text.clone(),
                    ));
                output.metadata.insert(
                    REMINDER_METADATA_KEY.to_owned(),
                    Value::String(reminder.text.clone()),
                );
                output.metadata.insert(
                    "repeat_tool_reminder_count".to_owned(),
                    Value::from(reminder.count),
                );
                Ok(output)
            }
            Err(mut error) => {
                error.message.push_str("\n\n");
                error.message.push_str(&reminder.text);
                error.metadata.insert(
                    REMINDER_METADATA_KEY.to_owned(),
                    Value::String(reminder.text.clone()),
                );
                error.metadata.insert(
                    "repeat_tool_reminder_count".to_owned(),
                    Value::from(reminder.count),
                );
                Err(error)
            }
        }
    }
}

/// Envolve uma tool com o observador de repetição.
#[must_use]
pub fn wrap(inner: Arc<dyn Tool>, state: SharedReminder) -> Arc<dyn Tool> {
    Arc::new(ReminderTool::new(inner, state))
}

/// Envolve todas as tools registradas no registry com o observador.
///
/// Os registros originais são substituídos por versões observadas, de modo que
/// o agente só enxerga as tools embrulhadas. Devolve quantas tools foram
/// substituídas.
pub fn install_on_registry(
    registry: &ToolRegistry,
    state: SharedReminder,
) -> Result<usize, ToolError> {
    let tools = registry.list();
    let mut installed = 0;
    for tool in tools {
        registry.unregister(tool.name());
        registry
            .register(wrap(tool, Arc::clone(&state)))
            .map_err(|error| ToolError::new(error.to_string()))?;
        installed += 1;
    }
    Ok(installed)
}

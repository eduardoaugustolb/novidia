//! Tool de skills exposta ao agente.
//!
//! O agente só recebe os resumos das skills; o corpo Markdown é carregado
//! sob demanda, quando o modelo decide usar a skill. É o mesmo contrato do
//! harness original: o catálogo entra no prompt e a invocação devolve o
//! conteúdo completo.

use std::sync::Arc;

use novidia_agent::{Tool, ToolContext, ToolError, ToolOutput, ToolRegistry};
use novidia_skill::{SkillCatalog, render_catalog_block, render_skill_content};
use serde_json::{Value, json};

pub(crate) fn model_skills(catalog: &SkillCatalog) -> Vec<&novidia_skill::Skill> {
    catalog
        .list()
        .into_iter()
        .filter(|skill| skill.invocation.model_invocable)
        .collect()
}

/// Tool that lists and loads the skills of the harness.
pub struct SkillTool {
    catalog: Arc<SkillCatalog>,
}

impl SkillTool {
    pub fn new(catalog: Arc<SkillCatalog>) -> Self {
        Self { catalog }
    }

    /// Registers the skill tool in an agent tool registry.
    pub fn register(catalog: Arc<SkillCatalog>, registry: &ToolRegistry) -> Result<(), String> {
        registry
            .register(Arc::new(SkillTool::new(catalog)))
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

#[async_trait::async_trait]
impl Tool for SkillTool {
    fn name(&self) -> &str {
        "skill"
    }

    fn description(&self) -> &str {
        "Lista as skills disponíveis ou carrega o corpo de uma skill. Use `action: \"list\"` para \
         ver o catálogo e `action: \"load\"` com `name` para ler as instruções completas de uma skill."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["list", "load"],
                    "description": "Ação executada sobre o catálogo de skills."
                },
                "name": {
                    "type": "string",
                    "description": "Nome da skill carregada, em kebab-case."
                }
            },
            "required": ["action"],
            "additionalProperties": false
        })
    }

    async fn execute(
        &self,
        arguments: Value,
        _context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let action = arguments
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list")
            .to_owned();
        match action.as_str() {
            "list" => {
                let skills = model_skills(&self.catalog);
                if skills.is_empty() {
                    return Ok(ToolOutput::text("Nenhuma skill disponível."));
                }
                Ok(ToolOutput::text(render_catalog_block(&skills)))
            }
            "load" => {
                let name = arguments
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::new("a ação `load` exige o campo `name`"))?;
                let skill = self
                    .catalog
                    .get(name)
                    .filter(|skill| skill.invocation.model_invocable)
                    .ok_or_else(|| {
                        ToolError::new(format!(
                            "a skill `{name}` não está disponível para invocação pelo modelo"
                        ))
                    })?;
                Ok(ToolOutput::text(render_skill_content(skill)))
            }
            other => Err(ToolError::new(format!(
                "ação desconhecida `{other}`; use `list` ou `load`"
            ))),
        }
    }
}

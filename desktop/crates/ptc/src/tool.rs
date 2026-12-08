//! Model-facing `run_code` tool.

use std::sync::Arc;

use novidia_agent::{
    Registration, Tool, ToolContext, ToolError, ToolMetadata, ToolOutput, ToolRegistry,
    ToolRegistryError,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::bindings::standard_bindings;
use crate::runtime::PtcRuntime;
use crate::types::{FilePolicy, PtcBinding, PtcMode, PtcRequest};

/// Description presented to the model.
const DESCRIPTION: &str = "\
Run a small program against the host workspace bindings and report what it printed and what it returned.

The program language is a deterministic expression language:
- literals: numbers, strings ('single' or \"double\" quotes), true, false, null;
- lists: [1, 2, 3] and maps: { \"key\": value };
- variables: let total = 1 + 2; and assignment: total = total + 1;
- operators: + - * / %, == != < <= > >=, && || !;
- calls: read_file(\"notes.txt\"), write_file(\"out.txt\", \"text\"), list_dir(\".\"), run_command(\"ls -la\");
- functions: let double = fn(x) { x * 2 }; double(21);
- output: print(\"text\") or inspect(value) writes one line to the captured stdout.

The mode selects the shape of the program: function_body (default) runs the program once and may use return; repl evaluates statements in sequence and keeps the environment for the same state owner; script evaluates statements in sequence and keeps the environment only when script persistence is enabled.
A failed program is reported with its diagnostic; fix the program and try again.";

/// Arguments accepted by the `run_code` tool.
#[derive(Debug, Deserialize)]
struct RunCodeArguments {
    /// Program source.
    code: String,
    /// Short summary of what the program does.
    #[serde(default)]
    description: Option<String>,
    /// Evaluation form of the program.
    #[serde(default)]
    mode: Option<String>,
    /// Elapsed budget in milliseconds.
    #[serde(default)]
    timeout_ms: Option<u64>,
    /// Owner of the retained environment.
    #[serde(default)]
    state_owner: Option<String>,
}

/// Tool that runs one program through a [`PtcRuntime`].
pub struct RunCodeTool {
    runtime: Arc<dyn PtcRuntime>,
    bindings: Vec<PtcBinding>,
    file_policy: FilePolicy,
    state_owner: Option<String>,
}

impl RunCodeTool {
    /// Builds a tool with the standard workspace bindings.
    pub fn new(runtime: Arc<dyn PtcRuntime>) -> Self {
        Self {
            runtime,
            bindings: standard_bindings(),
            file_policy: FilePolicy::default(),
            state_owner: None,
        }
    }

    /// Replaces the host bindings of the program.
    pub fn with_bindings(mut self, bindings: Vec<PtcBinding>) -> Self {
        self.bindings = bindings;
        self
    }

    /// Replaces the file policy of the program.
    pub fn with_file_policy(mut self, policy: FilePolicy) -> Self {
        self.file_policy = policy;
        self
    }

    /// Sets the owner of the retained environment.
    pub fn with_state_owner(mut self, owner: Option<String>) -> Self {
        self.state_owner = owner;
        self
    }
}

#[async_trait::async_trait]
impl Tool for RunCodeTool {
    fn name(&self) -> &str {
        "run_code"
    }

    fn description(&self) -> &str {
        DESCRIPTION
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["code"],
            "properties": {
                "code": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Program source in the PTC expression language."
                },
                "description": {
                    "type": "string",
                    "description": "Short summary of what the program does."
                },
                "mode": {
                    "type": "string",
                    "enum": ["function_body", "repl", "script"],
                    "description": "Evaluation form of the program. Defaults to function_body."
                },
                "timeout_ms": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Elapsed budget of the execution in milliseconds."
                },
                "state_owner": {
                    "type": "string",
                    "description": "Owner of the retained environment. Runs with the same owner share the environment."
                }
            }
        })
    }

    async fn execute(
        &self,
        arguments: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        if context.is_cancelled() {
            return Err(ToolError::new("tool call aborted"));
        }
        let arguments: RunCodeArguments = serde_json::from_value(arguments)
            .map_err(|error| ToolError::new(format!("invalid arguments: {error}")))?;
        if arguments.code.trim().is_empty() {
            return Err(ToolError::new("invalid arguments: code must not be empty"));
        }
        let mode = match arguments.mode.as_deref() {
            None => PtcMode::FunctionBody,
            Some(mode) => parse_mode(mode)?,
        };
        let state_owner = arguments.state_owner.or_else(|| self.state_owner.clone());
        let request = PtcRequest {
            program: arguments.code,
            mode,
            bindings: self.bindings.clone(),
            file_policy: self.file_policy,
            state_owner,
            timeout_ms: arguments.timeout_ms,
        };
        let result = self
            .runtime
            .run(request)
            .await
            .map_err(|error| ToolError::new(format!("PTC runtime error: {error}")))?;
        if context.is_cancelled() {
            return Err(ToolError::new("tool call aborted"));
        }

        let mut metadata = ToolMetadata::new();
        metadata.insert("stdout".to_owned(), json!(result.stdout));
        if let Some(description) = &arguments.description {
            metadata.insert("description".to_owned(), json!(description));
        }

        metadata.insert("value".to_owned(), json!(result.value));
        metadata.insert("durationMs".to_owned(), json!(result.duration_ms));
        metadata.insert("retained".to_owned(), json!(result.retained));
        if let Some(failure) = &result.error {
            let kind = serde_json::to_value(failure.kind)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_else(|| "exception".to_owned());
            metadata.insert(
                "error".to_owned(),
                json!({ "kind": kind, "message": failure.message }),
            );
            let mut message = format!("PTC program failed ({kind}): {}", failure.message);
            if !result.stdout.is_empty() {
                message.push_str("\n\ncaptured stdout:\n");
                message.push_str(&result.stdout);
            }
            return Err(ToolError::new(message).with_metadata(metadata));
        }

        let mut content = String::new();
        if !result.stdout.is_empty() {
            content.push_str("stdout:\n");
            content.push_str(&result.stdout);
            if !result.stdout.ends_with('\n') {
                content.push('\n');
            }
        }
        if let Some(value) = &result.value {
            content.push_str("value: ");
            content.push_str(&serde_json::to_string(value).unwrap_or_else(|_| value.to_string()));
            content.push('\n');
        }
        if content.is_empty() {
            content.push_str("The program finished without output.\n");
        }
        Ok(ToolOutput::text(content).with_metadata(metadata))
    }
}

fn parse_mode(mode: &str) -> Result<PtcMode, ToolError> {
    match mode.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "function_body" | "function" => Ok(PtcMode::FunctionBody),
        "repl" => Ok(PtcMode::Repl),
        "script" => Ok(PtcMode::Script),
        other => Err(ToolError::new(format!(
            "invalid arguments: unknown mode `{other}`; expected function_body, repl or script"
        ))),
    }
}

/// Registers the `run_code` tool with the standard workspace bindings.
pub fn register_ptc_tool(
    registry: &ToolRegistry,
    runtime: Arc<dyn PtcRuntime>,
) -> Result<Registration, ToolRegistryError> {
    registry.register(Arc::new(RunCodeTool::new(runtime)))
}

/// Registers a prepared `run_code` tool.
pub fn register_ptc_tool_with(
    registry: &ToolRegistry,
    tool: RunCodeTool,
) -> Result<Registration, ToolRegistryError> {
    registry.register(Arc::new(tool))
}

//! Host bindings exposed to a PTC program.
//!
//! The bindings reuse the workspace tools of `novidia-tools`, so path
//! confinement, size limits and diagnostics behave like the rest of the
//! harness. The file policy of the request is enforced here, before the host
//! tool runs: a violation becomes a diagnostic failure, never a panic.

use std::collections::HashMap;

use novidia_tools::{
    ListDirectoryTool, ReadFileTool, RunCommandTool, Tool, ToolContext, WriteFileTool,
};
use serde_json::json;

use crate::types::{BindingKind, FilePolicy, PtcBinding, PtcFailure, PtcFailureKind};
use crate::value::{Value, from_json};

/// Host functions available to one program.
pub(crate) struct HostBindings {
    context: ToolContext,
    policy: FilePolicy,
    kinds: HashMap<String, BindingKind>,
}

impl HostBindings {
    /// Builds the binding table of one execution.
    pub(crate) fn new(context: ToolContext, policy: FilePolicy, bindings: &[PtcBinding]) -> Self {
        let kinds = bindings
            .iter()
            .map(|binding| (binding.name.clone(), binding.kind))
            .collect();
        Self {
            context,
            policy,
            kinds,
        }
    }

    /// Whether the program may call the named binding.
    pub(crate) fn contains(&self, name: &str) -> bool {
        self.kinds.contains_key(name)
    }

    /// Calls one binding with positional arguments.
    pub(crate) async fn call(&self, name: &str, args: Vec<Value>) -> Result<Value, PtcFailure> {
        let Some(kind) = self.kinds.get(name).copied() else {
            return Err(PtcFailure::new(
                PtcFailureKind::Exception,
                format!("unknown binding `{name}`"),
            ));
        };
        self.check_policy(name, kind)?;
        let payload = self.build_arguments(name, kind, args)?;
        let output = match kind {
            BindingKind::ReadFile => ReadFileTool::new().call(payload, &self.context).await,
            BindingKind::WriteFile => WriteFileTool::new().call(payload, &self.context).await,
            BindingKind::ListDir => ListDirectoryTool::new().call(payload, &self.context).await,
            BindingKind::RunCommand => RunCommandTool::new().call(payload, &self.context).await,
        };
        match output {
            Ok(output) => Ok(from_json(&output.data)),
            Err(error) => Err(PtcFailure::new(
                PtcFailureKind::Exception,
                format!("{name} failed: {error}"),
            )),
        }
    }

    fn check_policy(&self, name: &str, kind: BindingKind) -> Result<(), PtcFailure> {
        let allowed = match (kind, self.policy) {
            (BindingKind::ReadFile | BindingKind::ListDir, FilePolicy::DenyAll) => false,
            (BindingKind::ReadFile | BindingKind::ListDir, _) => true,
            (BindingKind::WriteFile | BindingKind::RunCommand, FilePolicy::WorkspaceReadWrite) => {
                true
            }
            (BindingKind::WriteFile | BindingKind::RunCommand, _) => false,
        };
        if allowed {
            return Ok(());
        }
        Err(PtcFailure::new(
            PtcFailureKind::PolicyDenied,
            format!(
                "`{name}` is denied by the {} file policy",
                policy_name(self.policy)
            ),
        ))
    }

    fn build_arguments(
        &self,
        name: &str,
        kind: BindingKind,
        args: Vec<Value>,
    ) -> Result<serde_json::Value, PtcFailure> {
        let text_argument = |index: usize| -> Result<String, PtcFailure> {
            match args.get(index) {
                Some(Value::Text(text)) => Ok(text.clone()),
                Some(other) => Err(PtcFailure::new(
                    PtcFailureKind::Exception,
                    format!(
                        "`{name}` expects a string argument at position {}, found {}",
                        index + 1,
                        describe(other)
                    ),
                )),
                None => Err(PtcFailure::new(
                    PtcFailureKind::Exception,
                    format!("`{name}` expects {} argument(s)", expected_arity(kind)),
                )),
            }
        };
        match kind {
            BindingKind::ReadFile => Ok(json!({ "file_path": text_argument(0)? })),
            BindingKind::WriteFile => Ok(json!({
                "file_path": text_argument(0)?,
                "content": text_argument(1)?,
            })),
            BindingKind::ListDir => Ok(json!({ "path": text_argument(0)? })),
            BindingKind::RunCommand => {
                let command = text_argument(0)?;
                let mut payload = json!({ "command": command });
                if let Some(timeout) = args.get(1) {
                    match timeout {
                        Value::Number(milliseconds) => {
                            payload["timeout_ms"] = json!(milliseconds);
                        }
                        other => {
                            return Err(PtcFailure::new(
                                PtcFailureKind::Exception,
                                format!(
                                    "`{name}` expects a number timeout at position 2, found {}",
                                    describe(other)
                                ),
                            ));
                        }
                    }
                }
                Ok(payload)
            }
        }
    }
}

/// Human-readable name of a file policy.
pub(crate) fn policy_name(policy: FilePolicy) -> &'static str {
    match policy {
        FilePolicy::ReadOnly => "read-only",
        FilePolicy::WorkspaceReadWrite => "workspace read-write",
        FilePolicy::DenyAll => "deny-all",
    }
}

fn expected_arity(kind: BindingKind) -> usize {
    match kind {
        BindingKind::ReadFile | BindingKind::ListDir | BindingKind::RunCommand => 1,
        BindingKind::WriteFile => 2,
    }
}

fn describe(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => format!("boolean `{flag}`"),
        Value::Number(number) => format!("number `{number}`"),
        Value::Text(text) => format!("string {text:?}"),
        Value::List(_) => "a list".to_owned(),
        Value::Map(_) => "a map".to_owned(),
        Value::Function(_) => "a function".to_owned(),
    }
}

/// The bindings every program may use by default.
pub fn standard_bindings() -> Vec<PtcBinding> {
    vec![
        PtcBinding::new("read_file", BindingKind::ReadFile),
        PtcBinding::new("write_file", BindingKind::WriteFile),
        PtcBinding::new("list_dir", BindingKind::ListDir),
        PtcBinding::new("run_command", BindingKind::RunCommand),
    ]
}

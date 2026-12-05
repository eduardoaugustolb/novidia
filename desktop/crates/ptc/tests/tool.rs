//! The model-facing `run_code` tool.

use std::sync::Arc;

use novidia_agent::{CancellationToken, ContentBlock, Tool, ToolContext, ToolRegistry};
use novidia_ptc::{
    FilePolicy, InterpreterRuntime, RunCodeTool, RuntimeConfig, register_ptc_tool,
    standard_bindings,
};
use serde_json::json;

fn text_of(output: &novidia_agent::ToolOutput) -> String {
    output
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn run_code_returns_stdout_and_value() {
    let directory = tempfile::tempdir().expect("tempdir");
    let runtime = Arc::new(
        InterpreterRuntime::new(RuntimeConfig::new(directory.path()))
            .await
            .expect("runtime"),
    );
    let tool = RunCodeTool::new(runtime)
        .with_file_policy(FilePolicy::ReadOnly)
        .with_bindings(standard_bindings());
    let context = ToolContext::new("call-1", CancellationToken::new());

    let output = tool
        .execute(
            json!({
                "code": "print(\"hello\"); 1 + 1",
                "description": "prints a greeting"
            }),
            context,
        )
        .await
        .expect("tool output");
    let text = text_of(&output);
    assert!(text.contains("hello"), "{text}");
    assert!(text.contains("value: 2"), "{text}");
    assert_eq!(output.metadata.get("value"), Some(&json!(2)));
    assert_eq!(output.metadata.get("stdout"), Some(&json!("hello\n")));
}

#[tokio::test]
async fn run_code_reports_a_failing_program() {
    let directory = tempfile::tempdir().expect("tempdir");
    let runtime = Arc::new(
        InterpreterRuntime::new(RuntimeConfig::new(directory.path()))
            .await
            .expect("runtime"),
    );
    let tool = RunCodeTool::new(runtime);
    let context = ToolContext::new("call-2", CancellationToken::new());

    let error = tool
        .execute(json!({ "code": "missing + 1" }), context)
        .await
        .expect_err("tool error");
    assert!(error.message.contains("undefined variable"), "{error}");
    let reported = error.metadata.get("error").expect("error metadata");
    assert_eq!(reported["kind"], "exception");
}

#[tokio::test]
async fn registers_the_tool_in_the_agent_registry() {
    let directory = tempfile::tempdir().expect("tempdir");
    let runtime = Arc::new(
        InterpreterRuntime::new(RuntimeConfig::new(directory.path()))
            .await
            .expect("runtime"),
    );
    let registry = ToolRegistry::new();
    let registration = register_ptc_tool(&registry, runtime).expect("registration");
    assert_eq!(registration.name(), "run_code");

    let tool = registry.get("run_code").expect("tool");
    assert_eq!(tool.name(), "run_code");
    let schema = tool.parameters_schema();
    assert_eq!(schema["type"], "object");
    assert!(schema["properties"]["code"].is_object());
}

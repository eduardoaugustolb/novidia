use std::fs;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use novidia_tools::{
    ApprovalDecision, ApprovalHandler, ApprovalHandlerError, ApprovalPolicy, ApprovalRequest,
    EditFileTool, GlobTool, ReadFileTool, RunCommandTool, SearchTool, Tool, ToolContext, ToolError,
    ToolRegistry, WriteFileTool, register_standard_tools,
};
use serde_json::json;
use tempfile::TempDir;

#[derive(Default)]
struct RecordingApproval {
    requests: Mutex<Vec<ApprovalRequest>>,
    decision: Mutex<ApprovalDecision>,
}

#[async_trait]
impl ApprovalHandler for RecordingApproval {
    async fn request_approval(
        &self,
        request: ApprovalRequest,
    ) -> Result<ApprovalDecision, ApprovalHandlerError> {
        self.requests.lock().expect("approval lock").push(request);
        Ok(*self.decision.lock().expect("decision lock"))
    }
}

async fn context(root: &TempDir, policy: ApprovalPolicy) -> ToolContext {
    ToolContext::new(root.path())
        .await
        .expect("canonical root")
        .with_approval_policy(policy)
}

#[tokio::test]
async fn read_write_and_edit_round_trip() {
    let root = TempDir::new().expect("temp root");
    let ctx = context(&root, ApprovalPolicy::Always).await;
    let write = WriteFileTool::new();
    let output = write
        .call(
            json!({ "file_path": "notes.txt", "content": "alpha\nbeta\ngamma\n" }),
            &ctx,
        )
        .await
        .expect("write succeeds");
    assert_eq!(output.data["operation"], "create");

    let read = ReadFileTool::new();
    let output = read
        .call(
            json!({ "file_path": "notes.txt", "offset": 2, "limit": 1 }),
            &ctx,
        )
        .await
        .expect("read succeeds");
    assert_eq!(output.data["lines"][0]["number"], 2);
    assert_eq!(output.data["lines"][0]["text"], "beta");
    assert_eq!(output.data["totalLines"], 3);

    let edit = EditFileTool::new();
    let output = edit
        .call(
            json!({
                "file_path": "notes.txt",
                "old_string": "beta",
                "new_string": "BETA"
            }),
            &ctx,
        )
        .await
        .expect("edit succeeds");
    assert_eq!(output.data["matches"], 1);
    assert_eq!(
        fs::read_to_string(root.path().join("notes.txt")).expect("read back"),
        "alpha\nBETA\ngamma\n"
    );
}

#[tokio::test]
async fn edit_fails_when_match_is_not_unique() {
    let root = TempDir::new().expect("temp root");
    fs::write(root.path().join("file.txt"), "same\nsame\n").expect("seed");
    let ctx = context(&root, ApprovalPolicy::Always).await;
    let error = EditFileTool::new()
        .call(
            json!({
                "file_path": "file.txt",
                "old_string": "same",
                "new_string": "different"
            }),
            &ctx,
        )
        .await
        .expect_err("duplicate must fail");
    assert!(matches!(error, ToolError::EditNotUnique { matches: 2, .. }));
}

#[tokio::test]
async fn grep_and_glob_find_matching_files() {
    let root = TempDir::new().expect("temp root");
    fs::create_dir_all(root.path().join("src")).expect("src dir");
    fs::write(root.path().join("src/one.rs"), "fn one() {}\n").expect("one");
    fs::write(root.path().join("src/two.txt"), "needle\n").expect("two");
    let ctx = context(&root, ApprovalPolicy::Always).await;

    let search = SearchTool::new();
    let output = search
        .call(
            json!({ "pattern": "needle", "path": "src", "include": "*.txt" }),
            &ctx,
        )
        .await
        .expect("search succeeds");
    assert_eq!(output.data["matches"][0]["lineNumber"], 1);
    assert_eq!(output.data["matches"][0]["path"], "src/two.txt");

    let glob = GlobTool::new();
    let output = glob
        .call(json!({ "pattern": "**/*.rs", "path": "src" }), &ctx)
        .await
        .expect("glob succeeds");
    assert_eq!(output.data["paths"][0], "src/one.rs");
}

#[tokio::test]
async fn write_waits_for_approval_and_rejection_is_fail_closed() {
    let root = TempDir::new().expect("temp root");
    let approval = Arc::new(RecordingApproval::default());
    *approval.decision.lock().expect("decision lock") = ApprovalDecision::Reject;
    let ctx = context(&root, ApprovalPolicy::OnWrite)
        .await
        .with_approval_handler(approval.clone());
    let error = WriteFileTool::new()
        .call(json!({ "file_path": "denied.txt", "content": "no" }), &ctx)
        .await
        .expect_err("rejected write");
    assert!(matches!(error, ToolError::ApprovalRejected { .. }));
    assert!(!root.path().join("denied.txt").exists());
    assert_eq!(approval.requests.lock().expect("request lock").len(), 1);
}

#[tokio::test]
async fn allowed_approval_is_one_shot_and_trace_is_available() {
    let root = TempDir::new().expect("temp root");
    let approval = Arc::new(RecordingApproval::default());
    *approval.decision.lock().expect("decision lock") = ApprovalDecision::AllowOnce;
    let ctx = context(&root, ApprovalPolicy::OnWrite)
        .await
        .with_approval_handler(approval.clone());
    WriteFileTool::new()
        .call(
            json!({ "file_path": "allowed.txt", "content": "yes" }),
            &ctx,
        )
        .await
        .expect("approved write");
    assert!(root.path().join("allowed.txt").exists());
    assert_eq!(ctx.trace_entries().len(), 1);
    assert!(ctx.trace_entries()[0].approved);
}

#[tokio::test]
async fn paths_cannot_escape_the_root() {
    let root = TempDir::new().expect("temp root");
    let ctx = context(&root, ApprovalPolicy::Always).await;
    let error = ReadFileTool::new()
        .call(json!({ "file_path": "../outside.txt" }), &ctx)
        .await
        .expect_err("escape must fail");
    assert!(matches!(error, ToolError::PathEscape(_)));
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_traversal_is_blocked() {
    use std::os::unix::fs::symlink;

    let root = TempDir::new().expect("temp root");
    let outside = TempDir::new().expect("outside");
    fs::write(outside.path().join("secret.txt"), "secret").expect("secret");
    symlink(outside.path(), root.path().join("link")).expect("symlink");
    let ctx = context(&root, ApprovalPolicy::Always).await;
    let error = ReadFileTool::new()
        .call(json!({ "file_path": "link/secret.txt" }), &ctx)
        .await
        .expect_err("symlink must fail");
    assert!(matches!(error, ToolError::SymlinkTraversal(_)));
}

#[tokio::test]
async fn command_captures_stdout_stderr_and_exit_code() {
    let root = TempDir::new().expect("temp root");
    let ctx = context(&root, ApprovalPolicy::Always).await;
    let output = RunCommandTool::new()
        .call(
            json!({ "command": "printf out; printf err >&2; exit 3" }),
            &ctx,
        )
        .await
        .expect("command completes");
    assert_eq!(output.data["exitCode"], 3);
    assert_eq!(output.data["stdout"]["text"], "out");
    assert_eq!(output.data["stderr"]["text"], "err");
    assert!(output.content.contains("[exit code: 3]"));
}

#[tokio::test]
async fn registry_lists_schemas_and_dispatches_by_name() {
    let root = TempDir::new().expect("temp root");
    let ctx = context(&root, ApprovalPolicy::Always).await;
    let mut registry = ToolRegistry::new();
    register_standard_tools(&mut registry).expect("register tools");
    assert_eq!(registry.len(), 10);
    assert!(registry.contains("read_file"));
    assert!(registry.contains("run_command"));
    let schemas = registry.schemas();
    assert_eq!(schemas.len(), 10);
    assert_eq!(schemas[0].name, "read_file");
    assert_eq!(schemas[0].input_schema["type"], "object");

    fs::write(root.path().join("dispatch.txt"), "ok").expect("seed");
    let output = registry
        .dispatch("read_file", json!({ "file_path": "dispatch.txt" }), &ctx)
        .await
        .expect("dispatch succeeds");
    assert!(output.content.contains("ok"));
}

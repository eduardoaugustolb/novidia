//! Semantics of the PTC runtime: evaluation, bindings, policy and retention.

use novidia_ptc::{
    BindingKind, FilePolicy, InterpreterRuntime, PtcFailureKind, PtcMode, PtcRequest, PtcResult,
    PtcRuntime, RuntimeConfig, standard_bindings,
};
use serde_json::json;

async fn runtime(root: &std::path::Path) -> InterpreterRuntime {
    InterpreterRuntime::new(RuntimeConfig::new(root))
        .await
        .expect("runtime")
}

fn request(program: &str) -> PtcRequest {
    PtcRequest {
        program: program.to_owned(),
        mode: PtcMode::FunctionBody,
        bindings: standard_bindings(),
        file_policy: FilePolicy::ReadOnly,
        state_owner: None,
        timeout_ms: None,
    }
}

#[tokio::test]
async fn evaluates_literals_and_arithmetic() {
    let directory = tempfile::tempdir().expect("tempdir");
    let runtime = runtime(directory.path()).await;

    let result = runtime
        .run(request("let a = 2; let b = 3 * 4; a + b"))
        .await
        .expect("run");
    assert!(result.error.is_none(), "{:?}", result.error);
    assert_eq!(result.value, Some(json!(14)));

    let result = runtime
        .run(request("let flag = 3 > 2 && !false; flag"))
        .await
        .expect("run");
    assert_eq!(result.value, Some(json!(true)));

    let result = runtime
        .run(request("let data = { \"a\": 1, \"b\": [2, 3] }; data.b[1]"))
        .await
        .expect("run");
    assert_eq!(result.value, Some(json!(3)));

    let result = runtime
        .run(request("let double = fn(x) { x * 2 }; double(21)"))
        .await
        .expect("run");
    assert_eq!(result.value, Some(json!(42)));

    let result = runtime
        .run(request("let text = \"a\" + \"b\"; text"))
        .await
        .expect("run");
    assert_eq!(result.value, Some(json!("ab")));
}

#[tokio::test]
async fn calls_the_read_file_binding() {
    let directory = tempfile::tempdir().expect("tempdir");
    std::fs::write(directory.path().join("hello.txt"), "hello ptc\n").expect("write");
    let runtime = runtime(directory.path()).await;

    let result = runtime
        .run(request("read_file(\"hello.txt\")"))
        .await
        .expect("run");
    assert!(result.error.is_none(), "{:?}", result.error);
    let value = result.value.expect("value");
    assert_eq!(value["lines"][0]["text"], "hello ptc");
    assert_eq!(value["totalLines"], 1);
}

#[tokio::test]
async fn denies_file_operations_outside_the_policy() {
    let directory = tempfile::tempdir().expect("tempdir");
    let runtime = runtime(directory.path()).await;

    let mut denied = request("write_file(\"out.txt\", \"nope\")");
    denied.file_policy = FilePolicy::ReadOnly;
    let result = runtime.run(denied).await.expect("run");
    let failure = result.error.expect("failure");
    assert_eq!(failure.kind, PtcFailureKind::PolicyDenied);
    assert!(failure.message.contains("write_file"), "{failure:?}");

    let mut denied = request("read_file(\"hello.txt\")");
    denied.file_policy = FilePolicy::DenyAll;
    let result = runtime.run(denied).await.expect("run");
    let failure = result.error.expect("failure");
    assert_eq!(failure.kind, PtcFailureKind::PolicyDenied);

    let mut denied = request("run_command(\"ls\")");
    denied.file_policy = FilePolicy::ReadOnly;
    let result = runtime.run(denied).await.expect("run");
    let failure = result.error.expect("failure");
    assert_eq!(failure.kind, PtcFailureKind::PolicyDenied);
}

#[tokio::test]
async fn keeps_the_environment_of_one_repl_owner() {
    let directory = tempfile::tempdir().expect("tempdir");
    let runtime = runtime(directory.path()).await;

    let mut first = request("let x = 41");
    first.mode = PtcMode::Repl;
    first.state_owner = Some("agent-a".to_owned());
    let result = runtime.run(first).await.expect("run");
    assert!(result.error.is_none(), "{:?}", result.error);
    assert!(result.retained);

    let mut second = request("x + 1");
    second.mode = PtcMode::Repl;
    second.state_owner = Some("agent-a".to_owned());
    let result = runtime.run(second).await.expect("run");
    assert!(result.error.is_none(), "{:?}", result.error);
    assert_eq!(result.value, Some(json!(42)));

    let mut other = request("x + 1");
    other.mode = PtcMode::Repl;
    other.state_owner = Some("agent-b".to_owned());
    let result = runtime.run(other).await.expect("run");
    let failure = result.error.expect("failure");
    assert_eq!(failure.kind, PtcFailureKind::Exception);
    assert!(
        failure.message.contains("undefined variable"),
        "{failure:?}"
    );
}

#[tokio::test]
async fn drops_the_environment_of_a_function_body() {
    let directory = tempfile::tempdir().expect("tempdir");
    let runtime = runtime(directory.path()).await;

    let result = runtime.run(request("let x = 41")).await.expect("run");
    assert!(result.error.is_none());
    assert!(!result.retained);

    let result = runtime.run(request("x")).await.expect("run");
    let failure = result.error.expect("failure");
    assert_eq!(failure.kind, PtcFailureKind::Exception);
}

#[tokio::test]
async fn retains_script_state_only_with_persistence() {
    let directory = tempfile::tempdir().expect("tempdir");
    let runtime =
        InterpreterRuntime::new(RuntimeConfig::new(directory.path()).with_script_persistence(true))
            .await
            .expect("runtime");

    let mut first = request("let y = 7");
    first.mode = PtcMode::Script;
    first.state_owner = Some("owner".to_owned());
    let result = runtime.run(first).await.expect("run");
    assert!(result.error.is_none(), "{:?}", result.error);
    assert!(result.retained);

    let mut second = request("y * 3");
    second.mode = PtcMode::Script;
    second.state_owner = Some("owner".to_owned());
    let result = runtime.run(second).await.expect("run");
    assert_eq!(result.value, Some(json!(21)));

    let stateless = InterpreterRuntime::new(RuntimeConfig::new(directory.path()))
        .await
        .expect("runtime");
    let mut first = request("let y = 7");
    first.mode = PtcMode::Script;
    first.state_owner = Some("owner".to_owned());
    let result = stateless.run(first).await.expect("run");
    assert!(result.error.is_none(), "{:?}", result.error);
    assert!(!result.retained);
}

#[tokio::test(start_paused = true)]
async fn cancels_the_execution_on_timeout() {
    let directory = tempfile::tempdir().expect("tempdir");
    let runtime = runtime(directory.path()).await;

    let mut request = request("delay(5000)");
    request.timeout_ms = Some(50);
    let result = runtime.run(request).await.expect("run");
    let failure = result.error.expect("failure");
    assert_eq!(failure.kind, PtcFailureKind::Timeout);
    assert!(failure.message.contains("50 ms"), "{failure:?}");
}

#[tokio::test]
async fn reports_the_failure_of_a_broken_program() {
    let directory = tempfile::tempdir().expect("tempdir");
    let runtime = runtime(directory.path()).await;

    let result: PtcResult = runtime.run(request("1 +")).await.expect("run");
    let failure = result.error.expect("failure");
    assert_eq!(failure.kind, PtcFailureKind::Exception);
    assert!(failure.message.contains("syntax error"), "{failure:?}");

    let result = runtime.run(request("missing + 1")).await.expect("run");
    let failure = result.error.expect("failure");
    assert_eq!(failure.kind, PtcFailureKind::Exception);
}

#[tokio::test]
async fn captures_the_printed_output() {
    let directory = tempfile::tempdir().expect("tempdir");
    let runtime = runtime(directory.path()).await;

    let result = runtime
        .run(request("print(\"first\"); print(\"second\"); 1"))
        .await
        .expect("run");
    assert!(result.error.is_none(), "{:?}", result.error);
    assert_eq!(result.stdout, "first\nsecond\n");
    assert_eq!(result.value, Some(json!(1)));
}

#[tokio::test]
async fn writes_files_lists_directories_and_runs_commands() {
    let directory = tempfile::tempdir().expect("tempdir");
    let runtime = runtime(directory.path()).await;

    let mut write = request("write_file(\"out.txt\", \"written\")");
    write.file_policy = FilePolicy::WorkspaceReadWrite;
    let result = runtime.run(write).await.expect("run");
    assert!(result.error.is_none(), "{:?}", result.error);
    assert_eq!(
        std::fs::read_to_string(directory.path().join("out.txt")).expect("read"),
        "written"
    );

    let mut list = request("list_dir(\".\")");
    list.file_policy = FilePolicy::WorkspaceReadWrite;
    let result = runtime.run(list).await.expect("run");
    assert!(result.error.is_none(), "{:?}", result.error);
    let entries = result.value.expect("value")["entries"].clone();
    assert!(
        entries
            .as_array()
            .is_some_and(|entries| !entries.is_empty())
    );

    let mut command = request("run_command(\"echo hello-ptc\")");
    command.file_policy = FilePolicy::WorkspaceReadWrite;
    let result = runtime.run(command).await.expect("run");
    assert!(result.error.is_none(), "{:?}", result.error);
    let stdout = result.value.expect("value")["stdout"]["text"].clone();
    assert!(
        stdout
            .as_str()
            .is_some_and(|text| text.contains("hello-ptc")),
        "{stdout}"
    );
}

#[tokio::test]
async fn names_the_bindings_of_the_request() {
    let directory = tempfile::tempdir().expect("tempdir");
    std::fs::write(directory.path().join("hello.txt"), "hi\n").expect("write");
    let runtime = runtime(directory.path()).await;

    let mut request = request("read(\"hello.txt\")");
    request.bindings = vec![novidia_ptc::PtcBinding::new("read", BindingKind::ReadFile)];
    let result = runtime.run(request).await.expect("run");
    assert!(result.error.is_none(), "{:?}", result.error);
    assert_eq!(result.value.expect("value")["lines"][0]["text"], "hi");
}

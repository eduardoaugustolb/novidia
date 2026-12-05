use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use novidia_lsp::{ApprovalGate, ShellError, ShellRequest, ShellRunner};

struct Deny;

#[async_trait]
impl ApprovalGate for Deny {
    async fn approve(&self, _request: &ShellRequest) -> Result<bool, ShellError> {
        Ok(false)
    }
}

#[tokio::test]
async fn captures_stdout_stderr_environment_and_exit_code() {
    let runner = ShellRunner::new(Arc::new(novidia_lsp::AllowAll));
    let mut environment = HashMap::new();
    environment.insert("NOVIDIA_TEST".into(), "present".into());
    let result = runner
        .execute(ShellRequest {
            command: "printf '%s|%s' \"$NOVIDIA_TEST\" \"$2\"; printf error >&2; exit 7".into(),
            working_directory: None,
            environment,
            timeout: Duration::from_secs(2),
        })
        .await
        .expect("execute");
    assert_eq!(result.exit_code, Some(7));
    assert_eq!(result.stdout, "present|");
    assert_eq!(result.stderr, "error");
    assert!(!result.timed_out);
}

#[tokio::test]
async fn kills_commands_after_the_timeout() {
    let runner = ShellRunner::new(Arc::new(novidia_lsp::AllowAll));
    let result = runner
        .execute(ShellRequest {
            command: "printf started; sleep 30".into(),
            working_directory: None,
            environment: HashMap::new(),
            timeout: Duration::from_millis(100),
        })
        .await
        .expect("execute timeout case");
    assert!(result.timed_out);
    assert_eq!(result.exit_code, None);
    assert_eq!(result.stdout, "started");
}

#[tokio::test]
async fn requires_approval_before_execution() {
    let runner = ShellRunner::new(Arc::new(Deny));
    let error = runner
        .execute(ShellRequest {
            command: "touch forbidden".into(),
            working_directory: None,
            environment: HashMap::new(),
            timeout: Duration::from_secs(1),
        })
        .await
        .expect_err("denied command");
    assert!(matches!(error, ShellError::Denied));
}

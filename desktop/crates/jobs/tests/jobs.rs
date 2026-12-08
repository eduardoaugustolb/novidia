//! Real-process tests for the background job registry.

use std::time::Duration;

use novidia_jobs::{JobEvent, JobRegistry, JobRegistryConfig, JobSpec, JobStatus};

const WAIT_BOUND: Duration = Duration::from_secs(15);

/// A spec running `script` through `/bin/sh`.
fn shell(script: &str) -> JobSpec {
    JobSpec {
        command: "/bin/sh".to_owned(),
        args: vec!["-c".to_owned(), script.to_owned()],
        ..JobSpec::default()
    }
}

/// A command that never exits on its own.
fn blocking() -> JobSpec {
    shell("exec tail -f /dev/null")
}

#[tokio::test]
async fn spawn_runs_command_and_reports_output() {
    let registry = JobRegistry::new();
    let id = registry
        .spawn(shell("echo hello"))
        .await
        .expect("spawn should succeed");

    let outcome = tokio::time::timeout(WAIT_BOUND, registry.wait(&id))
        .await
        .expect("job should settle in time")
        .expect("job should exist");
    assert_eq!(outcome.status, JobStatus::Completed);
    assert_eq!(outcome.exit_code, Some(0));

    let output = registry.output(&id, 0).await;
    let text: String = output
        .chunks
        .iter()
        .map(|chunk| chunk.text.as_str())
        .collect();
    assert!(text.contains("hello"), "output was {text:?}");
    assert!(!output.truncated);

    let listed = registry.list().await;
    assert_eq!(listed.len(), 1);
    let summary = &listed[0];
    assert_eq!(summary.id, id);
    assert_eq!(summary.command, "/bin/sh");
    assert_eq!(summary.status, JobStatus::Completed);
    assert!(summary.pid.is_some());
    assert!(summary.finished_at_ms.is_some());
    assert!(summary.output_bytes > 0);

    let job = registry.get(&id).await.expect("job should be listed");
    assert_eq!(job.status, JobStatus::Completed);
    assert_eq!(job.exit_code, Some(0));
    assert!(job.finished_at_ms.is_some());
}

#[tokio::test]
async fn long_running_job_is_killed() {
    let registry = JobRegistry::new();
    let id = registry
        .spawn(blocking())
        .await
        .expect("spawn should succeed");

    registry.kill(&id).await.expect("kill should succeed");

    let outcome = tokio::time::timeout(WAIT_BOUND, registry.wait(&id))
        .await
        .expect("killed job should settle in time")
        .expect("job should exist");
    assert_eq!(outcome.status, JobStatus::Killed);
    assert_eq!(outcome.exit_code, None);

    let job = registry.get(&id).await.expect("job should still be listed");
    assert_eq!(job.status, JobStatus::Killed);
    assert!(job.finished_at_ms.is_some());
}

#[tokio::test]
async fn output_reads_are_coalesced_by_sequence() {
    let registry = JobRegistry::new();
    let id = registry
        .spawn(shell("printf out; printf err >&2"))
        .await
        .expect("spawn should succeed");

    tokio::time::timeout(WAIT_BOUND, registry.wait(&id))
        .await
        .expect("job should settle in time")
        .expect("job should exist");

    let first = registry.output(&id, 0).await;
    assert!(
        first.chunks.len() >= 2,
        "stdout and stderr land in separate chunks, got {:?}",
        first.chunks
    );
    let text: String = first
        .chunks
        .iter()
        .map(|chunk| chunk.text.as_str())
        .collect();
    assert!(text.contains("out"), "output was {text:?}");
    assert!(text.contains("err"), "output was {text:?}");
    assert!(!first.truncated);

    // A read does not consume: the same cursor returns the same chunks.
    let again = registry.output(&id, 0).await;
    assert_eq!(again.chunks, first.chunks);
    assert_eq!(again.seq, first.seq);

    // Advancing the cursor skips what was already read.
    let next = registry.output(&id, first.seq).await;
    assert!(next.chunks.is_empty());
    assert_eq!(next.seq, first.seq);
}

#[tokio::test]
async fn output_retention_is_bounded() {
    let config = JobRegistryConfig {
        output_cap_bytes: 16,
        ..JobRegistryConfig::default()
    };
    let registry = JobRegistry::with_config(config);
    let id = registry
        .spawn(shell("printf abcdefghijklmnopqrstuvwxyz0123456789"))
        .await
        .expect("spawn should succeed");

    tokio::time::timeout(WAIT_BOUND, registry.wait(&id))
        .await
        .expect("job should settle in time")
        .expect("job should exist");

    let output = registry.output(&id, 0).await;
    assert!(output.truncated, "retention must report lost output");
    let retained: usize = output.chunks.iter().map(|chunk| chunk.text.len()).sum();
    assert!(retained <= 16, "retained {retained} bytes, cap is 16");

    let job = registry.get(&id).await.expect("job should be listed");
    assert!(job.truncated);
    assert!(job.retained_bytes <= 16);
    assert!(job.output_bytes >= 36);
}

#[tokio::test]
async fn subscriber_receives_completion_notice() {
    let registry = JobRegistry::new();
    let id = registry
        .spawn(shell("echo done"))
        .await
        .expect("spawn should succeed");
    let mut events = registry.subscribe(&id);

    tokio::time::timeout(WAIT_BOUND, registry.wait(&id))
        .await
        .expect("job should settle in time")
        .expect("job should exist");

    loop {
        let event = tokio::time::timeout(WAIT_BOUND, events.recv())
            .await
            .expect("event should arrive in time")
            .expect("event channel should stay open");
        if let JobEvent::Finished { outcome, .. } = event {
            assert_eq!(outcome.status, JobStatus::Completed);
            break;
        }
    }
}

#[tokio::test]
async fn job_timeout_settles_as_failed() {
    let registry = JobRegistry::new();
    let mut spec = blocking();
    spec.timeout = Some(Duration::from_millis(150));
    let id = registry.spawn(spec).await.expect("spawn should succeed");

    let outcome = tokio::time::timeout(WAIT_BOUND, registry.wait(&id))
        .await
        .expect("job should settle in time")
        .expect("job should exist");
    assert_eq!(outcome.status, JobStatus::Failed);
    assert!(
        outcome
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("timed out"),
        "outcome was {outcome:?}"
    );
}

#[tokio::test]
async fn settled_jobs_are_removed_and_cleaned_up() {
    let registry = JobRegistry::new();
    let id = registry
        .spawn(shell("echo bye"))
        .await
        .expect("spawn should succeed");

    tokio::time::timeout(WAIT_BOUND, registry.wait(&id))
        .await
        .expect("job should settle in time")
        .expect("job should exist");

    registry.remove(&id).await.expect("remove should succeed");
    assert!(registry.get(&id).await.is_none());

    let second = registry
        .spawn(shell("echo again"))
        .await
        .expect("spawn should succeed");
    tokio::time::timeout(WAIT_BOUND, registry.wait(&second))
        .await
        .expect("job should settle in time")
        .expect("job should exist");

    let removed = registry.cleanup_finished(None).await;
    assert_eq!(removed, vec![second.clone()]);
    assert!(registry.list().await.is_empty());
}

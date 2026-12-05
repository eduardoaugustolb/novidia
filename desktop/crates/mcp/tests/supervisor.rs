//! The supervised lifecycle: reconnect after a lost connection, and stop.

use std::collections::BTreeMap;
use std::time::Duration;

use novidia_mcp::{ConnectionState, McpConnection, ReconnectPolicy, ServerConfig, StdioConfig};

fn crashing_server(marker: &std::path::Path) -> ServerConfig {
    let mut env = BTreeMap::new();
    env.insert(
        "FAKE_MCP_CRASH_ONCE_FILE".to_string(),
        marker.to_string_lossy().to_string(),
    );
    ServerConfig::Stdio(StdioConfig {
        command: env!("CARGO_BIN_EXE_fake-mcp-server").to_string(),
        env,
        ..StdioConfig::default()
    })
}

fn fast_policy() -> ReconnectPolicy {
    ReconnectPolicy {
        enabled: true,
        initial_delay_ms: 50,
        max_delay_ms: 200,
        max_attempts: 5,
    }
}

#[tokio::test]
async fn the_supervisor_reconnects_after_a_crash() {
    let directory =
        std::env::temp_dir().join(format!("novidia-mcp-supervisor-{}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("a temporary directory");
    let marker = directory.join("crashed-once");
    let _ = std::fs::remove_file(&marker);

    let connection = McpConnection::new("docs", crashing_server(&marker), fast_policy());
    connection
        .set_startup_timeout(Duration::from_secs(10))
        .await;
    connection.start().await.expect("the server connects");
    assert!(matches!(
        connection.state().await,
        ConnectionState::Connected { .. }
    ));
    let tools = connection.list_tools().await.expect("the tools are listed");
    assert_eq!(tools.len(), 1);
    connection.stop().await;
    assert_eq!(connection.state().await, ConnectionState::Closed);
    let _ = std::fs::remove_dir_all(&directory);
}

#[tokio::test]
async fn a_server_that_never_starts_is_reported() {
    let connection = McpConnection::new(
        "docs",
        ServerConfig::Stdio(StdioConfig {
            command: "novidia-mcp-does-not-exist".to_string(),
            ..StdioConfig::default()
        }),
        ReconnectPolicy::disabled(),
    );
    connection.set_startup_timeout(Duration::from_secs(5)).await;
    let error = connection
        .start()
        .await
        .expect_err("the server cannot start");
    assert_eq!(error.code(), "MCP_SERVER_UNAVAILABLE");
    assert!(matches!(
        connection.state().await,
        ConnectionState::Failed {
            reason: novidia_mcp::FailureReason::ReconnectDisabled,
            ..
        }
    ));
    connection.stop().await;
}

#[tokio::test]
async fn a_server_that_never_starts_times_out_when_it_may_reconnect() {
    let connection = McpConnection::new(
        "docs",
        ServerConfig::Stdio(StdioConfig {
            command: "novidia-mcp-does-not-exist".to_string(),
            ..StdioConfig::default()
        }),
        fast_policy(),
    );
    connection
        .set_startup_timeout(Duration::from_millis(300))
        .await;
    let error = connection
        .start()
        .await
        .expect_err("the server cannot start");
    assert_eq!(error.code(), "MCP_TIMEOUT");
    connection.stop().await;
}

#[tokio::test]
async fn an_invalid_reconnect_policy_is_refused() {
    let connection = McpConnection::new(
        "docs",
        ServerConfig::Stdio(StdioConfig {
            command: "novidia-mcp-does-not-exist".to_string(),
            ..StdioConfig::default()
        }),
        ReconnectPolicy {
            enabled: true,
            initial_delay_ms: 500,
            max_delay_ms: 100,
            max_attempts: 3,
        },
    );
    let error = connection.start().await.expect_err("the policy is invalid");
    assert_eq!(error.code(), "MCP_CONFIG_INVALID");
}

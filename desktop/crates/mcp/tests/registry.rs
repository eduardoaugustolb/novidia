//! The registry aggregates the tools of several servers.

use novidia_mcp::{McpRegistry, ServerConfig, StdioConfig};

fn fake_server() -> ServerConfig {
    ServerConfig::Stdio(StdioConfig {
        command: env!("CARGO_BIN_EXE_fake-mcp-server").to_string(),
        ..StdioConfig::default()
    })
}

#[tokio::test]
async fn the_registry_aggregates_the_tools_of_every_server() {
    let mut registry = McpRegistry::new();
    registry
        .register_config("docs", fake_server())
        .await
        .expect("the docs server is registered");
    registry
        .register_config("search", fake_server())
        .await
        .expect("the search server is registered");
    assert_eq!(
        registry.server_names(),
        vec!["docs".to_string(), "search".to_string()]
    );

    registry.start_all().await.expect("the servers start");

    let tools = registry.aggregate_tools().await;
    assert_eq!(tools.len(), 2);
    let (server, tool) = tools.get("mcp__docs__echo").expect("the docs tool");
    assert_eq!(server, "docs");
    assert_eq!(tool.name, "echo");
    assert!(tools.contains_key("mcp__search__echo"));

    let schemas = registry.tool_schemas().await;
    let schema = schemas.get("mcp__docs__echo").expect("the docs schema");
    assert_eq!(schema.server, "docs");
    assert_eq!(schema.input_schema.required, vec!["value".to_string()]);

    registry.stop_all().await;
}

#[tokio::test]
async fn a_duplicate_server_name_is_refused() {
    let mut registry = McpRegistry::new();
    registry
        .register_config("docs", fake_server())
        .await
        .expect("the docs server is registered");
    let error = registry
        .register_config("docs", fake_server())
        .await
        .expect_err("the name is taken");
    assert_eq!(error.code(), "MCP_REGISTRY_ERROR");
}

#[tokio::test]
async fn a_server_name_that_cannot_be_a_tool_name_is_refused() {
    let mut registry = McpRegistry::new();
    let error = registry
        .register_config("not a name", fake_server())
        .await
        .expect_err("the name is invalid");
    assert_eq!(error.code(), "MCP_REGISTRY_ERROR");
}

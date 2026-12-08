//! Discovery of the MCP servers declared in a configuration file.

use novidia_mcp::{HttpTransportMode, McpConfigFile, ServerConfig, StdioFraming};

const JSON_CONFIG: &str = r#"
{
  "mcpServers": {
    "docs": {
      "type": "stdio",
      "command": "docs-server",
      "args": ["--port", "0"],
      "env": { "DOCS_HOME": "/tmp/docs" }
    },
    "search": {
      "type": "http",
      "url": "https://mcp.example.com/mcp",
      "headers": { "X-Api-Key": "secret" },
      "timeout_ms": 1500
    },
    "events": {
      "type": "sse",
      "url": "https://mcp.example.com/sse"
    },
    "disabled": {
      "type": "stdio",
      "command": "off",
      "enabled": false
    }
  }
}
"#;

const YAML_CONFIG: &str = r#"
mcp_servers:
  docs:
    type: stdio
    command: docs-server
    args:
      - "--port"
      - "0"
    env:
      DOCS_HOME: /tmp/docs
  search:
    type: http
    url: https://mcp.example.com/mcp
    headers:
      X-Api-Key: secret
"#;

#[test]
fn a_json_configuration_is_read() {
    let file = McpConfigFile::from_text(JSON_CONFIG).expect("the configuration is valid");
    assert_eq!(file.servers.len(), 4);

    let docs = file.servers.get("docs").expect("the docs server");
    assert_eq!(docs.command.as_deref(), Some("docs-server"));
    assert_eq!(docs.args, vec!["--port".to_string(), "0".to_string()]);
    assert_eq!(
        docs.env.get("DOCS_HOME").map(String::as_str),
        Some("/tmp/docs")
    );

    let search = file.servers.get("search").expect("the search server");
    assert_eq!(search.url.as_deref(), Some("https://mcp.example.com/mcp"));
    assert_eq!(search.timeout_ms, Some(1500));

    let disabled = file.servers.get("disabled").expect("the disabled server");
    assert!(!disabled.is_enabled());
}

#[test]
fn a_yaml_configuration_is_read() {
    let file = McpConfigFile::from_text(YAML_CONFIG).expect("the configuration is valid");
    assert_eq!(file.servers.len(), 2);
    let docs = file.servers.get("docs").expect("the docs server");
    assert_eq!(docs.args, vec!["--port".to_string(), "0".to_string()]);
    assert_eq!(
        docs.env.get("DOCS_HOME").map(String::as_str),
        Some("/tmp/docs")
    );
}

#[test]
fn the_entries_resolve_into_transports() {
    let file = McpConfigFile::from_text(JSON_CONFIG).expect("the configuration is valid");
    let resolved = file.resolve().expect("the entries resolve");
    assert_eq!(resolved.len(), 3, "the disabled server is left out");

    match resolved.get("docs").expect("the docs server") {
        ServerConfig::Stdio(config) => {
            assert_eq!(config.command, "docs-server");
            assert_eq!(config.framing, StdioFraming::Lines);
        }
        other => panic!("expected a stdio server, got {other:?}"),
    }

    match resolved.get("search").expect("the search server") {
        ServerConfig::Http(config) => {
            assert_eq!(config.url, "https://mcp.example.com/mcp");
            assert_eq!(config.mode, HttpTransportMode::Streamable);
            assert_eq!(
                config.headers.get("X-Api-Key").map(String::as_str),
                Some("secret")
            );
        }
        other => panic!("expected an HTTP server, got {other:?}"),
    }

    match resolved.get("events").expect("the events server") {
        ServerConfig::Http(config) => {
            assert_eq!(config.mode, HttpTransportMode::Sse);
        }
        other => panic!("expected an SSE server, got {other:?}"),
    }
}

#[test]
fn the_reference_harness_transport_name_is_accepted() {
    let file = McpConfigFile::from_text(
        r#"{"mcp_servers":{"docs":{"transport":"stdio","command":"docs-server"}}}"#,
    )
    .expect("the configuration is valid");
    let resolved = file.resolve().expect("the entries resolve");
    assert!(matches!(resolved.get("docs"), Some(ServerConfig::Stdio(_))));
}

#[test]
fn an_entry_without_a_command_is_refused() {
    let file = McpConfigFile::from_text(r#"{"mcpServers":{"docs":{"type":"stdio"}}}"#)
        .expect("the configuration is valid");
    let error = file.resolve().expect_err("the entry is incomplete");
    assert_eq!(error.code(), "MCP_CONFIG_INVALID");
}

#[test]
fn an_unknown_field_is_refused() {
    let file = McpConfigFile::from_text(r#"{"mcpServers":{"docs":{"command":"x","weird":1}}}"#);
    let error = file.expect_err("the field is unknown");
    assert!(error.to_string().contains("weird"));
}

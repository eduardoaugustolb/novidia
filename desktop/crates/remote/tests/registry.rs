//! Testes de registro, despacho e validação de schema.

use async_trait::async_trait;
use novidia_remote::protocol::{RemoteMethod, RemoteSchema};
use novidia_remote::registry::{RemoteRegistry, RemoteService};
use serde_json::{Value, json};
use std::sync::Arc;

struct EchoService;

#[async_trait]
impl RemoteService for EchoService {
    fn methods(&self) -> Vec<RemoteMethod> {
        vec![
            RemoteMethod::new("ping"),
            RemoteMethod::with_schema(
                "greet",
                RemoteSchema::new(
                    "demo",
                    "greet",
                    json!({
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "minLength": 1 }
                        },
                        "required": ["name"],
                        "additionalProperties": false
                    }),
                ),
            ),
        ]
    }

    async fn call(
        &self,
        method: &str,
        params: Value,
    ) -> Result<Value, novidia_remote::RemoteError> {
        match method {
            "ping" => Ok(json!({ "pong": true })),
            "greet" => {
                let name = params.get("name").and_then(Value::as_str).ok_or_else(|| {
                    novidia_remote::RemoteError::new("demo/unknown", "missing name")
                })?;
                Ok(json!({ "hello": name }))
            }
            other => Err(novidia_remote::RemoteError::new(
                "demo/unknown-method",
                format!("unknown method {other}"),
            )),
        }
    }
}

#[tokio::test]
async fn dispatches_a_registered_namespace() {
    let mut registry = RemoteRegistry::new();
    registry
        .register("demo", Arc::new(EchoService))
        .expect("namespace registers");
    assert_eq!(registry.namespaces(), vec!["demo".to_string()]);

    let response = registry
        .dispatch(novidia_remote::RemoteRequest::new(
            "req-1",
            "demo",
            "ping",
            json!({}),
        ))
        .await;

    assert!(response.ok);
    assert_eq!(response.id, "req-1");
    assert_eq!(response.result, Some(json!({ "pong": true })));
    assert!(response.error.is_none());
}

#[tokio::test]
async fn reports_an_unknown_namespace() {
    let registry = RemoteRegistry::new();
    let response = registry
        .dispatch(novidia_remote::RemoteRequest::new(
            "req-2",
            "missing",
            "ping",
            json!({}),
        ))
        .await;

    assert!(!response.ok);
    let error = response.error.expect("error payload");
    assert_eq!(error.code, "namespace/not-found");
    assert!(!error.retryable);
}

#[tokio::test]
async fn reports_an_unknown_method() {
    let mut registry = RemoteRegistry::new();
    registry
        .register("demo", Arc::new(EchoService))
        .expect("namespace registers");

    let response = registry
        .dispatch(novidia_remote::RemoteRequest::new(
            "req-3",
            "demo",
            "nope",
            json!({}),
        ))
        .await;

    assert!(!response.ok);
    let error = response.error.expect("error payload");
    assert_eq!(error.code, "method/not-found");
}

#[tokio::test]
async fn reports_a_service_failure() {
    struct FailingService;

    #[async_trait]
    impl RemoteService for FailingService {
        fn methods(&self) -> Vec<RemoteMethod> {
            vec![RemoteMethod::new("boom")]
        }

        async fn call(
            &self,
            _method: &str,
            _params: Value,
        ) -> Result<Value, novidia_remote::RemoteError> {
            Err(novidia_remote::RemoteError::retryable(
                "demo/boom",
                "the service exploded",
            ))
        }
    }

    let mut registry = RemoteRegistry::new();
    registry
        .register("demo", Arc::new(FailingService))
        .expect("namespace registers");

    let response = registry
        .dispatch(novidia_remote::RemoteRequest::new(
            "req-4",
            "demo",
            "boom",
            json!({}),
        ))
        .await;

    assert!(!response.ok);
    let error = response.error.expect("error payload");
    assert_eq!(error.code, "demo/boom");
    assert!(error.retryable);
}

#[tokio::test]
async fn rejects_a_duplicate_namespace() {
    let mut registry = RemoteRegistry::new();
    registry
        .register("demo", Arc::new(EchoService))
        .expect("namespace registers");
    let error = registry
        .register("demo", Arc::new(EchoService))
        .expect_err("duplicate namespace is refused");
    assert_eq!(error.to_string(), "namespace already registered: demo");
}

#[tokio::test]
async fn validates_params_against_the_method_schema() {
    let mut registry = RemoteRegistry::new();
    registry
        .register("demo", Arc::new(EchoService))
        .expect("namespace registers");

    let response = registry
        .dispatch(novidia_remote::RemoteRequest::new(
            "req-5",
            "demo",
            "greet",
            json!({ "name": 42 }),
        ))
        .await;

    assert!(!response.ok);
    let error = response.error.expect("error payload");
    assert_eq!(error.code, "params/invalid");
    assert!(error.message.contains("expected type string"));
}

#[tokio::test]
async fn accepts_params_that_match_the_schema() {
    let mut registry = RemoteRegistry::new();
    registry
        .register("demo", Arc::new(EchoService))
        .expect("namespace registers");

    let response = registry
        .dispatch(novidia_remote::RemoteRequest::new(
            "req-6",
            "demo",
            "greet",
            json!({ "name": "Ada" }),
        ))
        .await;

    assert!(response.ok);
    assert_eq!(response.result, Some(json!({ "hello": "Ada" })));
}

#[test]
fn schema_reports_a_missing_required_property() {
    let schema = RemoteSchema::new(
        "demo",
        "greet",
        json!({
            "type": "object",
            "properties": { "name": { "type": "string" } },
            "required": ["name"]
        }),
    );

    let error = schema
        .validate(&json!({}))
        .expect_err("missing property is refused");
    assert!(
        error
            .to_string()
            .contains("missing required property `name`")
    );
}

#[test]
fn schema_accepts_any_value_when_empty() {
    let schema = RemoteSchema::any("demo", "anything");
    assert!(schema.validate(&json!([1, 2, 3])).is_ok());
}

//! End-to-end tests of the agent loop with fake providers.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::{FakeProvider, FixedResolver, NeverResolver, SilentProvider};
use novidia_agent::{
    AgentLoop, AgentLoopConfig, ApprovalPolicy, ApprovalPolicy as Policy, ChatMessage,
    ContentBlock, FinishReason, FunctionTool, MemorySession, ProviderEvent, Role, SessionEvent,
    SessionSink, ToolCall, ToolOutput,
};
use serde_json::json;

fn echo_tool(counter: Arc<AtomicUsize>) -> Arc<FunctionTool> {
    Arc::new(FunctionTool::new(
        "echo",
        "Repete o texto recebido",
        json!({
            "type": "object",
            "properties": { "text": { "type": "string" } },
            "required": ["text"],
            "additionalProperties": false
        }),
        false,
        move |arguments, _context| {
            let counter = Arc::clone(&counter);
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                let text = arguments
                    .get("text")
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .to_owned();
                Ok(ToolOutput::text(format!("echo: {text}")))
            }
        },
    ))
}

#[tokio::test]
async fn stops_replayed_tool_calls_even_with_new_ids_and_interleaving() {
    let calls = [
        ("1", "run_command", json!({"command": "./check.sh"})),
        ("2", "bash", json!({"command": "./other.sh"})),
        ("3", "bash", json!(r#"{ "command": "./check.sh" }"#)),
        ("4", "run_command", json!({"description": "Checking again", "command": "./check.sh"})),
        ("5", "bash", json!({"command": "./check.sh", "workdir": "."})),
        ("6", "bash", json!({"command": "./check.sh"})),
    ];
    let provider = Arc::new(FakeProvider::new(
        calls.into_iter().map(|(id, name, args)| {
            vec![ProviderEvent::ToolCall { call: ToolCall::new(id, name, args) }]
        }).collect(),
    ));
    let session = MemorySession::new();
    let counter = Arc::new(AtomicUsize::new(0));
    let registry = novidia_agent::ToolRegistry::new();
    for name in ["bash", "run_command"] {
        let executions = counter.clone();
        registry.register(Arc::new(FunctionTool::new(
            name, "Fake shell",
            json!({"type": "object", "required": ["command"]}),
            false,
            move |_, _| {
                let executions = executions.clone();
                async move {
                    executions.fetch_add(1, Ordering::SeqCst);
                    Ok(ToolOutput::text("success"))
                }
            },
        ))).expect("register fake shell");
    }
    let outcome = AgentLoop::new(Arc::new(session.clone()), provider, registry, Policy::Auto)
        .run().await.expect("the guard stops the loop");
    assert_eq!(outcome.reason, FinishReason::ToolLoop);
    assert_eq!(outcome.iterations, 6);
    assert_eq!(counter.load(Ordering::SeqCst), 4);
    assert!(session.history().await.expect("history").iter().any(|message| {
        message.role == Role::Tool && message.text().contains("Chamada repetida bloqueada")
    }));
}

#[tokio::test]
async fn nudges_then_stops_distinct_unknown_tools_without_progress() {
    let provider = Arc::new(FakeProvider::new(
        (0..4)
            .map(|index| vec![ProviderEvent::ToolCall {
                call: ToolCall::new(index.to_string(), format!("invented_{index}"), json!({})),
            }])
            .collect(),
    ));
    let outcome = AgentLoop::new(
        Arc::new(MemorySession::new()),
        provider.clone(),
        Default::default(),
        Policy::Auto,
    )
    .run()
    .await
    .expect("stop hallucinated tools");
    assert_eq!(outcome.reason, FinishReason::ToolLoop);
    assert_eq!(outcome.iterations, 4);
    assert!(provider.requests()[2].messages.iter().any(|message| {
        message.role == Role::System && message.text().contains("sem progresso")
    }));
}

#[tokio::test]
async fn allows_the_same_check_again_after_a_successful_edit() {
    let provider = Arc::new(FakeProvider::new(vec![
        vec![
            ProviderEvent::ToolCall { call: ToolCall::new("1", "run_command", json!({"text": "verify"})) },
            ProviderEvent::ToolCall { call: ToolCall::new("duplicate", "run_command", json!({"text": "verify"})) },
        ],
        vec![ProviderEvent::ToolCall { call: ToolCall::new("2", "run_command", json!({"text": "verify"})) }],
        vec![ProviderEvent::ToolCall { call: ToolCall::new("3", "edit_file", json!({"text": "fix"})) }],
        vec![ProviderEvent::ToolCall { call: ToolCall::new("4", "run_command", json!({"text": "verify"})) }],
        vec![ProviderEvent::TextDelta { text: "Verificado".to_owned() }],
    ]));
    let registry = novidia_agent::ToolRegistry::new();
    let checks = Arc::new(AtomicUsize::new(0));
    for (name, counter) in [("run_command", checks.clone()), ("edit_file", Arc::default())] {
        registry.register(Arc::new(FunctionTool::new(
            name, "Fake workspace tool", json!({"type": "object"}), false,
            move |_, _| {
                let counter = counter.clone();
                async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    Ok(ToolOutput::text("ok"))
                }
            },
        ))).expect("register");
    }
    let outcome = AgentLoop::new(
        Arc::new(MemorySession::new()), provider, registry, Policy::Auto,
    ).run().await.expect("complete");
    assert_eq!(outcome.reason, FinishReason::Completed);
    assert_eq!(checks.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn plan_mode_changes_model_context_without_rewriting_the_user_message() {
    let session = MemorySession::new();
    session.append(ChatMessage::user("Rever o fluxo")).await.expect("append");
    let provider = Arc::new(FakeProvider::new(vec![vec![ProviderEvent::TextDelta {
        text: "Plano".to_owned(),
    }]]));
    AgentLoop::new(Arc::new(session.clone()), provider.clone(), Default::default(), Policy::Auto)
        .with_config(AgentLoopConfig { plan_mode: true, ..Default::default() })
        .run().await.expect("plan");
    let requests = provider.requests();
    assert!(requests[0].messages.iter().any(|message| {
        message.role == Role::System && message.text().contains("Plan mode")
    }));
    let history = session.history().await.expect("history");
    assert_eq!(history[0].text(), "Rever o fluxo");
    assert_eq!(history.len(), 2);
}

#[tokio::test]
async fn goal_injects_system_context_without_rewriting_history() {
    let session = MemorySession::new();
    session.append(ChatMessage::user("comece")).await.expect("append");
    let provider = Arc::new(FakeProvider::new(vec![vec![ProviderEvent::TextDelta {
        text: "avançando".to_owned(),
    }]]));
    AgentLoop::new(Arc::new(session.clone()), provider.clone(), Default::default(), Policy::Auto)
        .with_config(AgentLoopConfig {
            goal: Some("Ship the release".to_owned()),
            ..Default::default()
        })
        .run()
        .await
        .expect("run");
    let requests = provider.requests();
    assert!(requests[0].messages.iter().any(|message| {
        message.role == Role::System
            && message.text().contains("Objetivo atual da sessão: Ship the release")
    }));
    // The injection is ephemeral: it is not persisted as a history message.
    let history = session.history().await.expect("history");
    assert!(history.iter().all(|message| !message.text().contains("Objetivo atual da sessão")));
}

#[tokio::test]
async fn loop_runs_llm_tool_call_and_final_answer() {
    let session = MemorySession::new();
    let provider = Arc::new(FakeProvider::new(vec![
        vec![
            ProviderEvent::TextDelta {
                text: "consultando".to_owned(),
            },
            ProviderEvent::ToolCall {
                call: ToolCall::new("call-1", "echo", json!({ "text": "oi" })),
            },
        ],
        vec![ProviderEvent::TextDelta {
            text: "resposta final".to_owned(),
        }],
    ]));

    let counter = Arc::new(AtomicUsize::new(0));
    let registry = novidia_agent::ToolRegistry::new();
    registry
        .register(echo_tool(Arc::clone(&counter)))
        .expect("tool registered");

    let loop_instance = AgentLoop::new(
        Arc::new(session.clone()),
        provider.clone(),
        registry,
        ApprovalPolicy::Auto,
    );

    let outcome = loop_instance.run().await.expect("run finishes");

    assert_eq!(outcome.reason, FinishReason::Completed);
    assert_eq!(outcome.iterations, 2);
    assert_eq!(counter.load(Ordering::SeqCst), 1);

    let final_message = outcome.final_message.expect("final message");
    assert_eq!(final_message.role, Role::Assistant);
    assert_eq!(final_message.text(), "resposta final");

    let events = session.events();
    assert!(matches!(
        events.first(),
        Some(SessionEvent::TextDelta { text }) if text == "consultando"
    ));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::ToolCall { .. }))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::ToolResult { result } if !result.is_error))
    );
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::Finished {
            reason: FinishReason::Completed
        }
    )));

    // The tool result is recorded in the session history.
    let messages = session.messages();
    let tool_message = messages
        .iter()
        .find(|message| message.role == Role::Tool)
        .expect("tool message");
    assert!(tool_message.text().contains("echo: oi"));

    // The registered tool is advertised to the model with its schema.
    let requests = provider.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].tools.len(), 1);
    assert_eq!(requests[0].tools[0].name, "echo");
    assert_eq!(
        requests[0].tools[0].parameters["properties"]["text"]["type"],
        "string"
    );
}

#[tokio::test]
async fn granted_approval_runs_the_tool() {
    let session = MemorySession::new();
    let provider = Arc::new(FakeProvider::new(vec![
        vec![ProviderEvent::ToolCall {
            call: ToolCall::new("call-1", "danger", json!({})),
        }],
        vec![ProviderEvent::TextDelta {
            text: "pronto".to_owned(),
        }],
    ]));

    let counter = Arc::new(AtomicUsize::new(0));
    let registry = novidia_agent::ToolRegistry::new();
    registry
        .register(Arc::new(FunctionTool::new(
            "danger",
            "Ferramenta perigosa",
            json!({ "type": "object" }),
            true,
            {
                let counter = Arc::clone(&counter);
                move |_arguments, _context| {
                    let counter = Arc::clone(&counter);
                    async move {
                        counter.fetch_add(1, Ordering::SeqCst);
                        Ok(ToolOutput::text("executado"))
                    }
                }
            },
        )))
        .expect("tool registered");

    let loop_instance = AgentLoop::new(
        Arc::new(session.clone()),
        provider,
        registry,
        ApprovalPolicy::AlwaysAsk,
    )
    .with_approval_resolver(FixedResolver::approved());

    let outcome = loop_instance.run().await.expect("run finishes");

    assert_eq!(outcome.reason, FinishReason::Completed);
    assert_eq!(counter.load(Ordering::SeqCst), 1);
    assert!(session.events().iter().any(|event| matches!(
        event,
        SessionEvent::ApprovalRequested { request } if request.tool_name == "danger"
    )));
    assert!(session.events().iter().any(|event| matches!(
        event,
        SessionEvent::ApprovalResolved { decision, .. } if decision.is_approved()
    )));
}

#[tokio::test]
async fn denied_approval_skips_the_tool() {
    let session = MemorySession::new();
    let provider = Arc::new(FakeProvider::new(vec![
        vec![ProviderEvent::ToolCall {
            call: ToolCall::new("call-1", "danger", json!({})),
        }],
        vec![ProviderEvent::TextDelta {
            text: "sem execução".to_owned(),
        }],
    ]));

    let counter = Arc::new(AtomicUsize::new(0));
    let registry = novidia_agent::ToolRegistry::new();
    registry
        .register(Arc::new(FunctionTool::new(
            "danger",
            "Ferramenta perigosa",
            json!({ "type": "object" }),
            true,
            {
                let counter = Arc::clone(&counter);
                move |_arguments, _context| {
                    let counter = Arc::clone(&counter);
                    async move {
                        counter.fetch_add(1, Ordering::SeqCst);
                        Ok(ToolOutput::text("executado"))
                    }
                }
            },
        )))
        .expect("tool registered");

    let loop_instance = AgentLoop::new(
        Arc::new(session.clone()),
        provider,
        registry,
        ApprovalPolicy::AlwaysAsk,
    )
    .with_approval_resolver(FixedResolver::denied());

    let outcome = loop_instance.run().await.expect("run finishes");

    assert_eq!(outcome.reason, FinishReason::Completed);
    assert_eq!(counter.load(Ordering::SeqCst), 0);
    assert!(session.events().iter().any(|event| matches!(
        event,
        SessionEvent::ToolResult { result } if result.is_error && result.text().contains("negada")
    )));
}

#[tokio::test(start_paused = true)]
async fn approval_timeout_denies_the_call() {
    let session = MemorySession::new();
    let provider = Arc::new(FakeProvider::new(vec![
        vec![ProviderEvent::ToolCall {
            call: ToolCall::new("call-1", "danger", json!({})),
        }],
        vec![ProviderEvent::TextDelta {
            text: "sem execução".to_owned(),
        }],
    ]));

    let counter = Arc::new(AtomicUsize::new(0));
    let registry = novidia_agent::ToolRegistry::new();
    registry
        .register(Arc::new(FunctionTool::new(
            "danger",
            "Ferramenta perigosa",
            json!({ "type": "object" }),
            true,
            {
                let counter = Arc::clone(&counter);
                move |_arguments, _context| {
                    let counter = Arc::clone(&counter);
                    async move {
                        counter.fetch_add(1, Ordering::SeqCst);
                        Ok(ToolOutput::text("executado"))
                    }
                }
            },
        )))
        .expect("tool registered");

    let loop_instance = AgentLoop::new(
        Arc::new(session.clone()),
        provider,
        registry,
        Policy::AlwaysAsk,
    )
    .with_approval_resolver(Arc::new(NeverResolver))
    .with_config(AgentLoopConfig {
        approval_timeout: Duration::from_secs(30),
        ..AgentLoopConfig::default()
    });

    let run = tokio::spawn(async move { loop_instance.run().await });
    tokio::time::sleep(Duration::from_secs(31)).await;
    let outcome = run.await.expect("task joins").expect("run finishes");

    assert_eq!(outcome.reason, FinishReason::Completed);
    assert_eq!(counter.load(Ordering::SeqCst), 0);
    assert!(session.events().iter().any(|event| matches!(
        event,
        SessionEvent::ApprovalResolved { decision, .. }
            if matches!(decision, novidia_agent::ApprovalDecision::Denied { .. })
    )));
}

#[tokio::test]
async fn tool_error_is_reported_to_the_model() {
    let session = MemorySession::new();
    let provider = Arc::new(FakeProvider::new(vec![
        vec![ProviderEvent::ToolCall {
            call: ToolCall::new("call-1", "broken", json!({})),
        }],
        vec![ProviderEvent::TextDelta {
            text: "erro tratado".to_owned(),
        }],
    ]));

    let registry = novidia_agent::ToolRegistry::new();
    registry
        .register(Arc::new(FunctionTool::new(
            "broken",
            "Falha de propósito",
            json!({ "type": "object" }),
            false,
            |_arguments, _context| async {
                Err(novidia_agent::ToolError::new("ferramenta quebrada"))
            },
        )))
        .expect("tool registered");

    let loop_instance = AgentLoop::new(
        Arc::new(session.clone()),
        provider,
        registry,
        ApprovalPolicy::Auto,
    );

    let outcome = loop_instance.run().await.expect("run finishes");

    assert_eq!(outcome.reason, FinishReason::Completed);
    assert!(session.events().iter().any(|event| matches!(
        event,
        SessionEvent::ToolResult { result }
            if result.is_error && result.text().contains("ferramenta quebrada")
    )));
}

#[tokio::test]
async fn invalid_arguments_do_not_run_the_tool() {
    let session = MemorySession::new();
    let provider = Arc::new(FakeProvider::new(vec![
        vec![ProviderEvent::ToolCall {
            call: ToolCall::new("call-1", "echo", json!({ "wrong": 1 })),
        }],
        vec![ProviderEvent::TextDelta {
            text: "argumento inválido".to_owned(),
        }],
    ]));

    let counter = Arc::new(AtomicUsize::new(0));
    let registry = novidia_agent::ToolRegistry::new();
    registry
        .register(echo_tool(Arc::clone(&counter)))
        .expect("tool registered");

    let loop_instance = AgentLoop::new(
        Arc::new(session.clone()),
        provider,
        registry,
        ApprovalPolicy::Auto,
    );

    loop_instance.run().await.expect("run finishes");

    assert_eq!(counter.load(Ordering::SeqCst), 0);
    assert!(session.events().iter().any(|event| matches!(
        event,
        SessionEvent::ToolResult { result }
            if result.is_error && result.text().contains("obrigatório")
    )));
}

#[tokio::test]
async fn cancellation_stops_the_run() {
    let session = MemorySession::new();
    let provider: Arc<dyn novidia_agent::ChatProvider> = Arc::new(SilentProvider);
    let registry = novidia_agent::ToolRegistry::new();

    let loop_instance = AgentLoop::new(
        Arc::new(session.clone()),
        provider,
        registry,
        ApprovalPolicy::Auto,
    );
    let token = loop_instance.cancellation_token();

    let run = tokio::spawn(async move { loop_instance.run().await });
    tokio::task::yield_now().await;
    token.cancel();
    let outcome = run.await.expect("task joins").expect("run finishes");

    assert_eq!(outcome.reason, FinishReason::Cancelled);
    assert!(session.events().iter().any(|event| matches!(
        event,
        SessionEvent::Finished {
            reason: FinishReason::Cancelled
        }
    )));
}

#[tokio::test]
async fn max_iterations_stops_the_loop() {
    let session = MemorySession::new();
    let provider = Arc::new(FakeProvider::new(vec![
        vec![ProviderEvent::ToolCall {
            call: ToolCall::new("call-1", "echo", json!({ "text": "a" })),
        }],
        vec![ProviderEvent::ToolCall {
            call: ToolCall::new("call-2", "echo", json!({ "text": "b" })),
        }],
    ]));

    let counter = Arc::new(AtomicUsize::new(0));
    let registry = novidia_agent::ToolRegistry::new();
    registry
        .register(echo_tool(Arc::clone(&counter)))
        .expect("tool registered");

    let loop_instance = AgentLoop::new(
        Arc::new(session.clone()),
        provider,
        registry,
        ApprovalPolicy::Auto,
    )
    .with_config(AgentLoopConfig {
        max_iterations: 2,
        ..AgentLoopConfig::default()
    });

    let outcome = loop_instance.run().await.expect("run finishes");

    assert_eq!(outcome.reason, FinishReason::MaxIterations);
    assert_eq!(counter.load(Ordering::SeqCst), 2);
}

fn fake_shell(counter: Arc<AtomicUsize>) -> Arc<FunctionTool> {
    Arc::new(FunctionTool::new(
        "bash",
        "Fake shell",
        json!({"type": "object", "required": ["command"]}),
        false,
        move |_, _| {
            let counter = Arc::clone(&counter);
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                Ok(ToolOutput::text("success"))
            }
        },
    ))
}

#[tokio::test]
async fn near_duplicate_probes_receive_loop_coaching_then_complete() {
    // Each round re-probes the same JSON file guessing a different key:
    // signatures differ so nothing is blocked, and every call succeeds,
    // yet the model is going in circles (the scm26-linux session shape).
    let probe = |key: &str| {
        format!(
            "python3 -c \"import json; data=json.load(open('.quality/unity-audit.json')); print(data['{key}'])\""
        )
    };
    let mut responses: Vec<Vec<ProviderEvent>> = ["scenes", "scene_groups", "missing_scripts", "totals"]
        .into_iter()
        .enumerate()
        .map(|(index, key)| {
            vec![ProviderEvent::ToolCall {
                call: ToolCall::new(
                    (index + 1).to_string(),
                    "bash",
                    json!({ "command": probe(key) }),
                ),
            }]
        })
        .collect();
    responses.push(vec![ProviderEvent::TextDelta {
        text: "GUID corrigido nas duas cenas.".to_owned(),
    }]);
    let provider = Arc::new(FakeProvider::new(responses));

    let counter = Arc::new(AtomicUsize::new(0));
    let registry = novidia_agent::ToolRegistry::new();
    registry
        .register(fake_shell(Arc::clone(&counter)))
        .expect("tool registered");

    let outcome = AgentLoop::new(
        Arc::new(MemorySession::new()),
        provider.clone(),
        registry,
        ApprovalPolicy::Auto,
    )
    .run()
    .await
    .expect("run finishes");

    assert_eq!(outcome.reason, FinishReason::Completed);
    assert_eq!(counter.load(Ordering::SeqCst), 4);
    assert_eq!(
        outcome.final_message.expect("msg").text(),
        "GUID corrigido nas duas cenas."
    );
    // By the 4th request two looping rounds were detected and the
    // coaching system message must be present.
    let requests = provider.requests();
    assert!(requests[3].messages.iter().any(|message| {
        message.role == Role::System && message.text().contains("quase a mesma consulta")
    }));
    // The first requests must not be coached yet.
    assert!(requests[0].messages.iter().all(|message| {
        message.role != Role::System || !message.text().contains("quase a mesma consulta")
    }));
}

#[tokio::test]
async fn max_iterations_ends_with_model_conclusion_not_harness_cut() {
    let session = MemorySession::new();
    let provider = Arc::new(FakeProvider::new(vec![
        vec![ProviderEvent::ToolCall {
            call: ToolCall::new("call-1", "echo", json!({ "text": "a" })),
        }],
        vec![ProviderEvent::ToolCall {
            call: ToolCall::new("call-2", "echo", json!({ "text": "b" })),
        }],
        vec![ProviderEvent::TextDelta {
            text: "Resumo: trabalho feito, verificação pendente.".to_owned(),
        }],
    ]));

    let counter = Arc::new(AtomicUsize::new(0));
    let registry = novidia_agent::ToolRegistry::new();
    registry
        .register(echo_tool(Arc::clone(&counter)))
        .expect("tool registered");

    let outcome = AgentLoop::new(
        Arc::new(session.clone()),
        provider.clone(),
        registry,
        ApprovalPolicy::Auto,
    )
    .with_config(AgentLoopConfig {
        max_iterations: 2,
        ..AgentLoopConfig::default()
    })
    .run()
    .await
    .expect("run finishes");

    assert_eq!(outcome.reason, FinishReason::MaxIterations);
    assert_eq!(outcome.iterations, 2);
    assert_eq!(counter.load(Ordering::SeqCst), 2);
    assert_eq!(
        outcome.final_message.expect("msg").text(),
        "Resumo: trabalho feito, verificação pendente."
    );
    // The conclusion round runs without tools.
    let requests = provider.requests();
    assert_eq!(requests.len(), 3);
    assert!(requests[2].tools.is_empty());
}

#[tokio::test]
async fn tool_loop_ends_with_model_conclusion_not_harness_cut() {
    let responses: Vec<Vec<ProviderEvent>> = (1..=4)
        .map(|id| {
            vec![ProviderEvent::ToolCall {
                call: ToolCall::new(id.to_string(), "bash", json!({"command": "./check.sh"})),
            }]
        })
        .chain([vec![ProviderEvent::TextDelta {
            text: "Repeti a mesma verificação; nada novo concluído.".to_owned(),
        }]])
        .collect();
    let provider = Arc::new(FakeProvider::new(responses));

    let counter = Arc::new(AtomicUsize::new(0));
    let registry = novidia_agent::ToolRegistry::new();
    registry
        .register(fake_shell(Arc::clone(&counter)))
        .expect("tool registered");

    let outcome = AgentLoop::new(
        Arc::new(MemorySession::new()),
        provider,
        registry,
        ApprovalPolicy::Auto,
    )
    .run()
    .await
    .expect("run finishes");

    assert_eq!(outcome.reason, FinishReason::ToolLoop);
    assert_eq!(outcome.iterations, 4);
    assert_eq!(counter.load(Ordering::SeqCst), 2);
    assert_eq!(
        outcome.final_message.expect("msg").text(),
        "Repeti a mesma verificação; nada novo concluído."
    );
}

#[tokio::test]
async fn assistant_message_keeps_the_tool_call() {
    let session = MemorySession::new();
    session
        .append(ChatMessage::user("olá"))
        .await
        .expect("append user message");

    let provider = Arc::new(FakeProvider::new(vec![vec![ProviderEvent::TextDelta {
        text: "oi".to_owned(),
    }]]));

    let loop_instance = AgentLoop::new(
        Arc::new(session.clone()),
        provider,
        novidia_agent::ToolRegistry::new(),
        ApprovalPolicy::Auto,
    );

    loop_instance.run().await.expect("run finishes");

    let messages = session.messages();
    assert_eq!(
        messages.first().map(|message| message.role),
        Some(Role::User)
    );
    assert!(matches!(
        messages.get(1).map(|message| message.content.first()),
        Some(Some(ContentBlock::Text { .. }))
    ));
}

struct FlakyProvider {
    attempts: AtomicUsize,
}

#[async_trait::async_trait]
impl novidia_agent::ChatProvider for FlakyProvider {
    fn id(&self) -> &str {
        "flaky"
    }

    async fn stream(
        &self,
        _request: novidia_agent::ChatRequest,
    ) -> Result<
        futures::stream::BoxStream<'static, Result<ProviderEvent, novidia_agent::ProviderError>>,
        novidia_agent::ProviderError,
    > {
        let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
        if attempt == 0 {
            return Err(novidia_agent::ProviderError::Request(
                "HTTP 429 rate limit exceeded".to_owned(),
            ));
        }
        Ok(futures::stream::iter(vec![Ok(ProviderEvent::TextDelta {
            text: "recuperado após retry".to_owned(),
        }), Ok(ProviderEvent::Done)])
        .pipe(Box::pin))
    }
}

trait PipeExt: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl<S> PipeExt for S {}

#[tokio::test]
async fn transient_provider_error_retries_and_succeeds() {
    let session = MemorySession::new();
    session
        .append(ChatMessage::user("teste"))
        .await
        .expect("append");

    let provider = Arc::new(FlakyProvider {
        attempts: AtomicUsize::new(0),
    });
    let loop_instance = AgentLoop::new(
        Arc::new(session),
        provider.clone(),
        novidia_agent::ToolRegistry::new(),
        ApprovalPolicy::Auto,
    )
    .with_config(AgentLoopConfig {
        retry: novidia_agent::RetryConfig {
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(5),
            ..Default::default()
        },
        ..AgentLoopConfig::default()
    });

    let outcome = loop_instance.run().await.expect("recovers");
    assert_eq!(outcome.reason, FinishReason::Completed);
    assert_eq!(
        outcome.final_message.expect("msg").text(),
        "recuperado após retry"
    );
    assert_eq!(provider.attempts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn repairs_fenced_json_and_trailing_comma_in_tool_arguments() {
    let session = MemorySession::new();
    let provider = Arc::new(FakeProvider::new(vec![
        vec![ProviderEvent::ToolCall {
            call: ToolCall::new(
                "call-1",
                "echo",
                json!("```json\n{\"text\": \"reparado\",}\n```"),
            ),
        }],
        vec![ProviderEvent::TextDelta {
            text: "ok".to_owned(),
        }],
    ]));

    let counter = Arc::new(AtomicUsize::new(0));
    let registry = novidia_agent::ToolRegistry::new();
    registry
        .register(echo_tool(Arc::clone(&counter)))
        .expect("register");

    let loop_instance = AgentLoop::new(
        Arc::new(session.clone()),
        provider,
        registry,
        ApprovalPolicy::Auto,
    );
    let outcome = loop_instance.run().await.expect("run");
    assert_eq!(outcome.reason, FinishReason::Completed);
    assert_eq!(counter.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn unknown_tool_suggests_closest_registered_name() {
    let session = MemorySession::new();
    let provider = Arc::new(FakeProvider::new(vec![
        vec![ProviderEvent::ToolCall {
            call: ToolCall::new("call-1", "read", json!({})),
        }],
        vec![ProviderEvent::TextDelta {
            text: "corrigido".to_owned(),
        }],
    ]));

    let registry = novidia_agent::ToolRegistry::new();
    registry
        .register(Arc::new(FunctionTool::new(
            "read_file",
            "Lê arquivo",
            json!({ "type": "object" }),
            false,
            |_args, _ctx| async { Ok(ToolOutput::text("ok")) },
        )))
        .expect("register");

    let loop_instance = AgentLoop::new(
        Arc::new(session.clone()),
        provider,
        registry,
        ApprovalPolicy::Auto,
    );
    let outcome = loop_instance.run().await.expect("run");
    assert_eq!(outcome.reason, FinishReason::Completed);
    let tool_msg = session
        .messages()
        .into_iter()
        .find(|m| m.role == Role::Tool)
        .expect("tool msg");
    assert!(tool_msg.text().contains("read_file"));
}

#[tokio::test]
async fn empty_replies_exhaust_retries_without_completing() {
    let provider = Arc::new(FakeProvider::new(vec![vec![], vec![ProviderEvent::TextDelta { text: " ".into() }]]));
    let session = MemorySession::new();
    let result = AgentLoop::new(Arc::new(session.clone()), provider.clone(), Default::default(), Policy::Auto)
        .with_config(AgentLoopConfig {
            retry: novidia_agent::RetryConfig { initial_backoff: Duration::ZERO, ..Default::default() },
            ..Default::default()
        }).run().await;
    assert!(result.unwrap_err().to_string().contains("sem texto"));
    assert_eq!(provider.request_count(), 2);
    assert!(session.history().await.expect("history").is_empty());
}

#[tokio::test]
async fn acts_on_a_promise_and_requires_a_terminal_todo_status() {
    for status in ["done", "blocked"] {
        let todo = |id, status| vec![ProviderEvent::ToolCall {
            call: ToolCall::new(id, "update_todo", json!({"status":status})),
        }];
        let reply = |text: &str| vec![ProviderEvent::TextDelta { text: text.into() }];
        let provider = Arc::new(FakeProvider::new(vec![
            reply("Vou rodar os testes agora."), todo("1", "in_progress"),
            reply("Resumo intermediário."), todo("2", status), reply("Resultado final."),
        ]));
        let registry = novidia_agent::ToolRegistry::new();
        registry.register(Arc::new(FunctionTool::new(
            "update_todo", "Atualiza a tarefa", json!({"type":"object"}), false,
            |args, _| async move {
                Ok(ToolOutput::text(json!({"todo":{"id":"task", "status":args["status"]}}).to_string()))
            },
        ))).expect("register");
        let outcome = AgentLoop::new(Arc::new(MemorySession::new()), provider, registry, Policy::Auto)
            .run().await.expect("run");
        assert_eq!(outcome.iterations, 5);
        assert_eq!(outcome.final_message.expect("answer").text(), "Resultado final.");
    }
}

#[tokio::test]
async fn shell_work_with_identical_output_allows_reverification() {
    let mut rounds: Vec<_> = ["check", "check", "fix", "check", "format", "lint", "build"]
        .iter().enumerate().map(|(i, command)| vec![ProviderEvent::ToolCall {
            call: ToolCall::new(i.to_string(), "bash", json!({"command":command})),
        }]).collect();
    rounds.push(vec![ProviderEvent::TextDelta { text: "Verificado.".into() }]);
    let registry = novidia_agent::ToolRegistry::new();
    let runs = Arc::new(AtomicUsize::new(0));
    let count = runs.clone();
    registry.register(Arc::new(FunctionTool::new(
        "bash", "Fake shell", json!({"type":"object"}), false,
        move |_, _| { count.fetch_add(1, Ordering::SeqCst); async { Ok(ToolOutput::text("ok")) } },
    ))).expect("register");
    let outcome = AgentLoop::new(Arc::new(MemorySession::new()), Arc::new(FakeProvider::new(rounds)), registry, Policy::Auto)
        .run().await.expect("complete");
    assert_eq!(outcome.reason, FinishReason::Completed);
    assert_eq!(runs.load(Ordering::SeqCst), 7);
}

#[tokio::test]
async fn resumes_truncation_without_executing_incomplete_calls() {
    let provider = Arc::new(FakeProvider::scripted([
        vec![Ok(ProviderEvent::TextDelta { text: "Parcial.".into() }),
             Ok(ProviderEvent::ToolCall { call: ToolCall::new("x", "echo", json!({"text":"incompleto"})) }),
             Err(novidia_agent::ProviderError::OutputLimit("length".into()))],
        vec![Ok(ProviderEvent::TextDelta { text: "Conclusão.".into() }), Ok(ProviderEvent::Done)],
    ].into()));
    let registry = novidia_agent::ToolRegistry::new();
    let calls = Arc::new(AtomicUsize::new(0));
    registry.register(echo_tool(calls.clone())).expect("register");
    let outcome = AgentLoop::new(Arc::new(MemorySession::new()), provider.clone(), registry, Policy::Auto)
        .run().await.expect("resumed");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(outcome.reason, FinishReason::Completed);
    assert_eq!(outcome.final_message.expect("answer").text(), "Parcial.Conclusão.");
    assert!(provider.requests()[1].messages.iter().any(|message| message.text() == "Parcial."));
}

#[tokio::test]
async fn interrupted_partial_stream_is_never_replayed() {
    let provider = Arc::new(FakeProvider::scripted([
        vec![Ok(ProviderEvent::TextDelta { text: "Parcial".into() })],
    ].into()));
    let result = AgentLoop::new(Arc::new(MemorySession::new()), provider.clone(), Default::default(), Policy::Auto)
        .run().await;
    assert!(matches!(result, Err(novidia_agent::AgentError::PartialStream(_))));
    assert_eq!(provider.request_count(), 1);
}

#[tokio::test]
async fn goal_recovery_keeps_tools_available_but_duplicates_blocked() {
    for (command, reason, executions) in [
        ("./verify.sh", FinishReason::Completed, 3),
        ("./check.sh", FinishReason::ToolLoop, 2),
    ] {
        let mut responses: Vec<_> = (1..=5)
            .map(|id| {
                let cmd = if id == 5 { command } else { "./check.sh" };
                vec![ProviderEvent::ToolCall {
                    call: ToolCall::new(id.to_string(), "bash", json!({"command": cmd})),
                }]
            })
            .collect();
        responses.push(vec![ProviderEvent::TextDelta {
            text: "Resultado da verificação".to_owned(),
        }]);
        let provider = Arc::new(FakeProvider::new(responses));
        let counter = Arc::new(AtomicUsize::new(0));
        let registry = novidia_agent::ToolRegistry::new();
        registry.register(fake_shell(counter.clone())).expect("shell");
        let outcome = AgentLoop::new(
            Arc::new(MemorySession::new()),
            provider.clone(),
            registry,
            Policy::Auto,
        )
        .with_config(AgentLoopConfig {
            goal: Some("Verificar a mudança".to_owned()),
            ..Default::default()
        })
        .run()
        .await
        .expect("recovery");
        assert_eq!(outcome.reason, reason);
        assert_eq!(counter.load(Ordering::SeqCst), executions);
        let requests = provider.requests();
        assert!(!requests[4].tools.is_empty());
        for cue in ["Retome o objetivo agora", "Objetivo atual da sessão: Verificar a mudança"] {
            assert!(requests[4].messages.iter().any(|message| {
                message.role == Role::System && message.text().contains(cue)
            }));
        }
        assert_eq!(requests[5].tools.is_empty(), executions == 2);
        assert!(requests[5].messages.iter().all(|message| {
            !message.text().contains("Retome o objetivo agora")
        }));
    }
}

#[tokio::test]
async fn overflow_preserves_request_goal_and_parallel_tool_results() {
    let session = MemorySession::new();
    for message in [
        ChatMessage::user("antigo"),
        ChatMessage::assistant("anterior"),
        ChatMessage::user("Verifique ambos"),
    ] {
        session.append(message).await.expect("append");
    }
    let provider = Arc::new(FakeProvider::scripted([
        vec![
            Ok(ProviderEvent::ToolCall { call: ToolCall::new("a", "echo", json!({"text":"A"})) }),
            Ok(ProviderEvent::ToolCall { call: ToolCall::new("b", "echo", json!({"text":"B"})) }),
            Ok(ProviderEvent::Done),
        ],
        vec![Err(novidia_agent::ProviderError::Request("context_length".into()))],
        vec![Ok(ProviderEvent::TextDelta { text: "A e B".into() }), Ok(ProviderEvent::Done)],
    ].into()));
    let registry = novidia_agent::ToolRegistry::new();
    registry.register(echo_tool(Arc::default())).expect("echo");
    AgentLoop::new(Arc::new(session), provider.clone(), registry, Policy::Auto)
        .with_config(AgentLoopConfig { goal: Some("Validar".into()), ..Default::default() })
        .run().await.expect("retry");
    let requests = provider.requests();
    let retry = &requests[2].messages;
    assert_eq!(retry.iter().map(|m| m.role).collect::<Vec<_>>(),
        [Role::User, Role::Assistant, Role::Tool, Role::Tool, Role::System]);
    assert_eq!(retry[0].text(), "Verifique ambos");
    assert!(retry[4].text().contains("Objetivo atual da sessão: Validar"));
    assert!(retry[4].text().contains("apenas para consultar"));
}

#[tokio::test]
async fn signal_metadata_marks_command_as_failed() {
    let registry = novidia_agent::ToolRegistry::new();
    registry.register(Arc::new(FunctionTool::new(
        "bash", "Shell", json!({"type":"object"}), false,
        |_, _| async {
            let mut output = ToolOutput::text("terminated");
            output.metadata.insert("data".into(), json!({"exitCode": null, "signal": "15"}));
            Ok(output)
        },
    ))).expect("shell");
    let provider = Arc::new(FakeProvider::new(vec![
        vec![ProviderEvent::ToolCall { call: ToolCall::new("a", "bash", json!({})) }],
        vec![ProviderEvent::TextDelta { text: "Interrompido".into() }],
    ]));
    let session = MemorySession::new();
    AgentLoop::new(Arc::new(session.clone()), provider, registry, Policy::Auto)
        .run().await.expect("run");
    let history = session.history().await.expect("history");
    assert!(matches!(&history[1].content[0], ContentBlock::ToolResult { result } if result.is_error));
}

#[tokio::test]
async fn live_goal_extends_budget_only_after_productive_round() {
    for active in [false, true] {
        let provider = Arc::new(FakeProvider::new(vec![
            vec![ProviderEvent::ToolCall {
                call: ToolCall::new("call-1", "bash", json!({"command": "./check.sh"})),
            }],
            vec![ProviderEvent::TextDelta { text: "Verificado.".to_owned() }],
        ]));
        let registry = novidia_agent::ToolRegistry::new();
        registry.register(fake_shell(Arc::new(AtomicUsize::new(0)))).expect("shell");
        let outcome = AgentLoop::new(
            Arc::new(MemorySession::new()), provider.clone(), registry, Policy::Auto,
        )
        .with_config(AgentLoopConfig { max_iterations: 1, ..Default::default() })
        .with_active_goal(move || active.then(|| "Verificar a mudança".to_owned()))
        .run().await.expect("run");
        assert_eq!(outcome.reason, if active { FinishReason::Completed } else { FinishReason::MaxIterations });
        assert_eq!(!provider.requests()[1].tools.is_empty(), active);
    }
}

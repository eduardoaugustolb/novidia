use novidia_team::{Guard, GuardDecision, GuardPolicy, PolicyEffect, ToolInvocation};

#[test]
fn guard_blocks_denied_tool() {
    let guard = Guard::new(vec![GuardPolicy::deny_tools(
        "no-bash",
        vec!["bash".to_string()],
        "execução de shell não é permitida",
    )]);

    let decision = guard.evaluate(&ToolInvocation::new("bash").with_command("ls -la"));
    assert!(!decision.is_allowed());
    assert_eq!(decision.reason(), Some("execução de shell não é permitida"));
    assert!(matches!(
        decision,
        GuardDecision::Deny {
            matched_policy: Some(_),
            ..
        }
    ));
}

#[test]
fn guard_allows_unknown_tool() {
    let guard = Guard::new(vec![GuardPolicy::deny_tools(
        "no-bash",
        vec!["bash".to_string()],
        "execução de shell não é permitida",
    )]);

    let decision = guard.evaluate(&ToolInvocation::new("read").with_path("/tmp/arquivo.txt"));
    assert!(decision.is_allowed());
}

#[test]
fn guard_blocks_denied_path() {
    let guard = Guard::new(vec![GuardPolicy::deny_paths(
        "no-etc",
        vec!["/etc/**".to_string()],
        "escrita em /etc não é permitida",
    )]);

    let blocked = guard.evaluate(
        &ToolInvocation::new("write")
            .with_path("/etc/passwd")
            .with_arguments(serde_json::json!({"x": 1})),
    );
    assert!(!blocked.is_allowed());

    let allowed =
        guard.evaluate(&ToolInvocation::new("write").with_path("/home/usuario/arquivo.txt"));
    assert!(allowed.is_allowed());
}

#[test]
fn guard_blocks_denied_command() {
    let guard = Guard::new(vec![GuardPolicy::deny_commands(
        "no-rm",
        vec!["rm -rf *".to_string()],
        "comando destrutivo bloqueado",
    )]);

    let decision = guard.evaluate(&ToolInvocation::new("bash").with_command("rm -rf /tmp/build"));
    assert!(!decision.is_allowed());

    let allowed = guard.evaluate(&ToolInvocation::new("bash").with_command("ls -la"));
    assert!(allowed.is_allowed());
}

#[test]
fn guard_scopes_policy_to_role() {
    let guard = Guard::new(vec![
        GuardPolicy::deny_tools(
            "reviewer-readonly",
            vec!["write".to_string()],
            "revisores não escrevem",
        )
        .for_roles(vec!["reviewer".to_string()]),
    ]);

    let blocked = guard.evaluate(
        &ToolInvocation::new("write")
            .with_role("reviewer")
            .with_path("/tmp/x"),
    );
    assert!(!blocked.is_allowed());

    let allowed = guard.evaluate(
        &ToolInvocation::new("write")
            .with_role("builder")
            .with_path("/tmp/x"),
    );
    assert!(allowed.is_allowed());
}

#[test]
fn deny_by_default_fails_closed() {
    let guard = Guard::deny_by_default(vec![GuardPolicy::allow_tools(
        "allow-read",
        vec!["read".to_string()],
        "leitura liberada",
    )]);

    let allowed = guard.evaluate(&ToolInvocation::new("read"));
    assert!(allowed.is_allowed());

    let blocked = guard.evaluate(&ToolInvocation::new("write"));
    assert!(!blocked.is_allowed());
    assert!(blocked.reason().is_some());
}

#[test]
fn guard_error_carries_reason() {
    let guard = Guard::new(vec![GuardPolicy::deny_tools(
        "no-bash",
        vec!["bash".to_string()],
        "shell bloqueado",
    )]);
    let error = guard
        .check(&ToolInvocation::new("bash"))
        .expect_err("operação deve ser bloqueada");
    assert!(error.to_string().contains("shell bloqueado"));
    assert!(matches!(error, novidia_team::TeamError::PolicyDenied(_)));
}

#[test]
fn policy_effect_is_respected() {
    let policy = GuardPolicy {
        id: "deny".into(),
        effect: PolicyEffect::Deny,
        tools: Some(vec!["*".into()]),
        paths: None,
        commands: None,
        agents: None,
        roles: None,
        reason: "tudo bloqueado".into(),
    };
    let guard = Guard::new(vec![policy]);
    let decision = guard.evaluate(&ToolInvocation::new("qualquer-coisa"));
    assert!(!decision.is_allowed());
}

use std::sync::Arc;

use async_trait::async_trait;
use novidia_team::{
    AgentExecutor, AgentId, AgentOutput, AgentRequest, ApprovalOutcome, Approver, CallbackApprover,
    InteractionDecision, InteractionMode, InteractionPolicy, ToolInvocation,
};

struct AllowApprover;

#[async_trait]
impl Approver for AllowApprover {
    async fn request(
        &self,
        _request: novidia_team::ApprovalRequest,
    ) -> Result<ApprovalOutcome, novidia_team::TeamError> {
        Ok(ApprovalOutcome::Allowed)
    }
}

struct DenyApprover;

#[async_trait]
impl Approver for DenyApprover {
    async fn request(
        &self,
        _request: novidia_team::ApprovalRequest,
    ) -> Result<ApprovalOutcome, novidia_team::TeamError> {
        Ok(ApprovalOutcome::Denied)
    }
}

struct DelegatingExecutor;

#[async_trait]
impl AgentExecutor for DelegatingExecutor {
    async fn execute(&self, request: AgentRequest) -> Result<AgentOutput, novidia_team::TeamError> {
        Ok(AgentOutput {
            text: format!("delegado para {}", request.agent_id),
            structured: None,
            tool_calls: vec![],
        })
    }
}

#[tokio::test]
async fn auto_mode_allows_without_asking() {
    let policy = InteractionPolicy::new(InteractionMode::Auto);
    let outcome = policy
        .authorize(&ToolInvocation::new("write"), None, None)
        .await
        .expect("fluxo automático");
    assert!(matches!(
        outcome.decision,
        InteractionDecision::Allowed { .. }
    ));
}

#[tokio::test]
async fn read_only_mode_blocks_mutating_tools() {
    let policy = InteractionPolicy::new(InteractionMode::ReadOnly);
    let blocked = policy
        .authorize(&ToolInvocation::new("write"), None, None)
        .await
        .expect("fluxo somente leitura");
    assert!(matches!(
        blocked.decision,
        InteractionDecision::Denied { .. }
    ));

    let allowed = policy
        .authorize(&ToolInvocation::new("read"), None, None)
        .await
        .expect("leitura permitida");
    assert!(matches!(
        allowed.decision,
        InteractionDecision::Allowed { .. }
    ));
}

#[tokio::test]
async fn ask_mode_uses_the_approver_callback() {
    let policy = InteractionPolicy::new(InteractionMode::Ask);
    let outcome = policy
        .authorize(&ToolInvocation::new("write"), Some(&AllowApprover), None)
        .await
        .expect("aprovação");
    assert!(matches!(
        outcome.decision,
        InteractionDecision::Allowed { .. }
    ));

    let error = policy
        .authorize(&ToolInvocation::new("write"), Some(&DenyApprover), None)
        .await
        .expect_err("aprovação negada");
    assert!(matches!(error, novidia_team::TeamError::ApprovalDenied));
}

#[tokio::test]
async fn ask_mode_fails_closed_without_approver() {
    let policy = InteractionPolicy::new(InteractionMode::Ask);
    let error = policy
        .authorize(&ToolInvocation::new("write"), None, None)
        .await
        .expect_err("sem aprovador");
    assert!(matches!(
        error,
        novidia_team::TeamError::ApprovalUnavailable
    ));
}

#[tokio::test]
async fn callback_approver_is_supported() {
    let approver = CallbackApprover::new(|_request| Box::pin(async { ApprovalOutcome::Allowed }));
    let policy = InteractionPolicy::new(InteractionMode::Ask);
    let outcome = policy
        .authorize(&ToolInvocation::new("write"), Some(&approver), None)
        .await
        .expect("aprovação via callback");
    assert!(matches!(
        outcome.decision,
        InteractionDecision::Allowed { .. }
    ));
}

#[tokio::test]
async fn delegate_mode_routes_to_the_delegate_agent() {
    let policy = InteractionPolicy::new(InteractionMode::Delegate)
        .with_delegate(AgentId::new("especialista"));
    let outcome = policy
        .authorize(
            &ToolInvocation::new("write").with_path("/tmp/x"),
            None,
            Some(&DelegatingExecutor),
        )
        .await
        .expect("delegação");

    match outcome.decision {
        InteractionDecision::Delegated { to } => assert_eq!(to, AgentId::new("especialista")),
        other => panic!("decisão inesperada: {other:?}"),
    }
    assert!(outcome.output.is_some());
}

#[tokio::test]
async fn delegate_mode_without_target_is_denied() {
    let policy = InteractionPolicy::new(InteractionMode::Delegate);
    let outcome = policy
        .authorize(&ToolInvocation::new("write"), None, None)
        .await
        .expect("decisão");
    assert!(matches!(
        outcome.decision,
        InteractionDecision::Denied { .. }
    ));
}

#[test]
fn approval_list_restricts_which_tools_need_approval() {
    let policy = InteractionPolicy::new(InteractionMode::Ask)
        .with_approval_tools(vec!["write".into(), "bash".into()]);
    assert!(policy.requires_approval("write"));
    assert!(!policy.requires_approval("read"));

    let policy = InteractionPolicy::new(InteractionMode::Ask);
    assert!(policy.requires_approval("anything"));
}

#[test]
fn policy_round_trips_through_serde() {
    let policy = InteractionPolicy::new(InteractionMode::Delegate).with_delegate(AgentId::new("x"));
    let json = serde_json::to_string(&policy).expect("serialização");
    let parsed: InteractionPolicy = serde_json::from_str(&json).expect("desserialização");
    assert_eq!(parsed.mode, InteractionMode::Delegate);
    assert_eq!(parsed.delegate_to, Some(AgentId::new("x")));
}

#[test]
fn approver_trait_object_is_usable() {
    let approver: Arc<dyn Approver> = Arc::new(AllowApprover);
    assert!(Arc::strong_count(&approver) >= 1);
}

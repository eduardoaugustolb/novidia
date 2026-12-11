//! Testes do registro de aprovações pendentes do runtime.

use novidia_agent::types::{ApprovalDecision, ApprovalRequest};
use novidia_host::ApprovalProvider;
use novidia_runtime::approvals::{Approvals, PendingApprovalRegistry};
use serde_json::json;

fn request(id: &str, tool: &str) -> ApprovalRequest {
    ApprovalRequest {
        id: id.to_owned(),
        tool_name: tool.to_owned(),
        call_id: Some(format!("call-{id}")),
        reason: None,
        arguments: Some(json!({ "path": "/tmp/arquivo.txt" })),
    }
}

#[tokio::test]
async fn a_aprova_pendente_expoe_a_tool_os_argumentos_e_o_horario() {
    let registry = PendingApprovalRegistry::default();
    let approvals = Approvals::new(registry.clone());
    let (sender, receiver) = tokio::sync::oneshot::channel();
    registry.register(&request("approval-1", "delete_file"), "sessao-1", sender);

    let pending = ApprovalProvider::pending(&approvals).await;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, "approval-1");
    assert_eq!(pending[0].tool, "delete_file");
    assert_eq!(pending[0].session_id.as_deref(), Some("sessao-1"));
    assert_eq!(pending[0].arguments["path"], "/tmp/arquivo.txt");
    assert!(!pending[0].created_at.is_empty());

    let outcome = approvals
        .approve(
            "delete_file",
            novidia_host::ApproveToolRequest {
                approval_id: Some("approval-1".to_owned()),
                session_id: None,
                approved: true,
                decision: None,
            },
        )
        .await
        .expect("a aprovação é aceita");
    assert!(outcome.approved);

    let decision = receiver
        .await
        .expect("o aprovador recebe a decisão")
        .clone();
    assert_eq!(decision, ApprovalDecision::Approved);
    assert!(ApprovalProvider::pending(&approvals).await.is_empty());
}

#[tokio::test]
async fn as_aprova_co_da_sessao_sao_removidas_no_fim_do_turno() {
    let registry = PendingApprovalRegistry::default();
    let approvals = Approvals::new(registry.clone());
    for (id, session) in [
        ("approval-1", "sessao-1"),
        ("approval-2", "sessao-1"),
        ("approval-3", "sessao-2"),
    ] {
        let (sender, _receiver) = tokio::sync::oneshot::channel();
        registry.register(&request(id, "run_command"), session, sender);
    }

    let removed = registry.clear_session("sessao-1");
    assert_eq!(removed, 2);

    let pending = ApprovalProvider::pending(&approvals).await;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, "approval-3");
}

#[tokio::test]
async fn sessao_expoe_aprovacao_pendente_e_limpa_se_cancelada() {
    use novidia_agent::approval::ApprovalResolver;
    use novidia_runtime::approvals::SessionApprovalResolver;

    let registry = PendingApprovalRegistry::default();
    let resolver = SessionApprovalResolver::new("sessao-1", registry.clone(), None);

    let fut = resolver.resolve(request("approval-99", "write_file"));
    let mut pinned = Box::pin(fut);

    // Avança a future até registrar a aprovação no registry.
    let waker = futures::task::noop_waker();
    let mut cx = std::task::Context::from_waker(&waker);
    assert!(std::future::Future::poll(pinned.as_mut(), &mut cx).is_pending());

    let for_session = registry
        .pending_for_session("sessao-1")
        .expect("a sessão deve expor a aprovação pendente");
    assert_eq!(for_session.id, "approval-99");
    assert_eq!(for_session.tool, "write_file");
    assert!(registry.pending_for_session("sessao-2").is_none());

    // Ao cancelar/dropar a future antes da resposta, a entrada pendente é removida.
    drop(pinned);
    assert!(registry.pending_for_session("sessao-1").is_none());
}

#[tokio::test]
async fn modo_de_aprovacao_persiste_no_settings_e_sobrevive_ao_restart() {
    let home = tempfile::tempdir().expect("home temporário");
    let store = std::sync::Arc::new(novidia_host::SettingsStore::new(home.path()));
    let approvals = Approvals::new(PendingApprovalRegistry::default()).with_settings_store(store);

    let mode = ApprovalProvider::set_approval_mode(
        &approvals,
        novidia_host::ApprovalMode::Yolo,
    )
    .await
    .expect("modo aplicado");
    assert_eq!(mode, novidia_host::ApprovalMode::Yolo);

    // Um store novo sobre o mesmo home (reinício do host) enxerga o modo.
    let reopened = novidia_host::SettingsStore::new(home.path());
    let state = reopened.state().await.expect("settings carregados");
    assert_eq!(state["approvalMode"], "yolo");

    // Modo inválido continua rejeitado pela validação do host.
    let rejected = reopened.apply(&json!({ "approvalMode": "turbo" })).await;
    assert!(rejected.is_err());
}

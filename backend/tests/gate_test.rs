use novidia_backend::models::{AnyModel, ModelId};
use novidia_backend::proxy::gate::*;
use novidia_backend::proxy::signal::AbortSignal;
use std::collections::HashSet;
use std::sync::Arc;

fn gate(accounts: usize, per_model: i64, queue: i64, max_wait: i64) -> Arc<Gate> {
    Gate::new(
        None,
        per_model,
        queue,
        max_wait,
        vec![false; accounts],
        Box::new(|_, _| true),
        None,
        None,
    )
}

fn kimi() -> AnyModel {
    AnyModel::Playground(ModelId::Kimi)
}

#[tokio::test]
async fn entra_e_sai_respeitando_limite_por_conta() {
    let g = gate(2, 99, 10, 500);
    let s = AbortSignal::new();
    let a = g.enter(kimi(), &s).await.unwrap();
    let b = g.enter(kimi(), &s).await.unwrap();
    assert_ne!(a.index(), b.index());
    // terceira: fila até timeout (500ms) -> BusyError de fila
    let err = g.enter(kimi(), &s).await.unwrap_err();
    match err {
        GateEnterError::Busy(e) => assert_eq!(e.message(), "O Playground não atendeu a requisição dentro do tempo da fila."),
        // pode estourar como fila-cheia se a fila estiver no limite; aqui capacidade 10, então timeout
        other => panic!("esperava Busy, veio {other}"),
    }
    a.release();
    let c = g.enter(kimi(), &s).await.unwrap();
    assert_eq!(c.index(), a.index());
    b.release();
    c.release();
    let snap = g.snapshot();
    assert_eq!(snap.accounts[0].in_flight, 0);
    assert_eq!(snap.accounts[1].in_flight, 0);
}

#[tokio::test]
async fn fila_cheia_rejeita_imediatamente() {
    let g = gate(1, 1, 1, 2_000);
    let s = AbortSignal::new();
    let _held = g.enter(kimi(), &s).await.unwrap();
    let g2 = g.clone();
    let waiter = tokio::spawn(async move {
        let sig = AbortSignal::new();
        g2.enter(kimi(), &sig).await
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let err = g.enter(kimi(), &s).await.unwrap_err();
    match err {
        GateEnterError::Busy(e) => assert_eq!(e.message(), "O Playground está com a fila cheia."),
        other => panic!("esperava fila cheia, veio {other}"),
    }
    waiter.abort();
}

#[tokio::test]
async fn cooldown_derruba_so_a_conta_atingida() {
    let g = gate(2, 99, 10, 500);
    let s = AbortSignal::new();
    let a = g.enter(kimi(), &s).await.unwrap();
    let idx = a.index();
    g.cooldown(60_000, Some(idx));
    a.release();
    let b = g.enter(kimi(), &s).await.unwrap();
    assert_ne!(b.index(), idx, "conta em cooldown não recebe trabalho");
    b.release();
    // Com outra conta livre, cooldownLeft retorna 0 e retryAfter vira 1 (como no TS).
    assert_eq!(g.retry_after(), 1);
    assert_eq!(g.snapshot().cooldown_ms, 0);
}

#[tokio::test]
async fn aborta_enquanto_espera_na_fila() {
    // account_concurrency=1: com uma conta só, o limite padrão seria infinito.
    let g = Gate::new(None, 99, 10, 5_000, vec![false], Box::new(|_, _| true), Some(1), None);
    let s = AbortSignal::new();
    let _held = g.enter(kimi(), &s).await.unwrap();
    let sig = AbortSignal::new();
    let sig2 = sig.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        sig2.abort();
    });
    let err = g.enter(kimi(), &sig).await.unwrap_err();
    match err {
        GateEnterError::Upstream(e) => assert_eq!(e.status(), 499),
        other => panic!("esperava 499, veio {other}"),
    }
}

#[tokio::test]
async fn troca_de_conta_respeita_exclusao() {
    let g = gate(2, 99, 10, 500);
    let s = AbortSignal::new();
    let a = g.enter(kimi(), &s).await.unwrap();
    let first = a.index();
    let mut exclude = HashSet::new();
    exclude.insert(first);
    let next = a.switch_account(&exclude, None, false).unwrap();
    assert_ne!(next, first);
    assert_eq!(a.index(), next);
    // release devolve a vaga da conta nova
    a.release();
    let snap = g.snapshot();
    let total: i64 = snap.accounts.iter().map(|x| x.in_flight).sum();
    assert_eq!(total, 0);
}

#[tokio::test]
async fn circuito_abre_e_admite_probe() {
    let g = gate(1, 99, 10, 500);
    let s = AbortSignal::new();
    g.record_model_outcome(kimi(), false, false);
    g.record_model_outcome(kimi(), false, false);
    // duas falhas seguidas dentro da janela abrem o circuito por 15s
    let err = g.enter(kimi(), &s).await.unwrap_err();
    match err {
        GateEnterError::Upstream(e) => {
            assert_eq!(e.status(), 503);
            assert_eq!(e.message(), "O modelo está temporariamente indisponível.");
        }
        other => panic!("esperava circuito 503, veio {other}"),
    }
    assert!(g.circuit_error(kimi()).is_some());
}

#[tokio::test]
async fn sem_contas_e_modo_incompativel_dao_503() {
    let g = gate(0, 99, 10, 100);
    let s = AbortSignal::new();
    let err = g.enter(kimi(), &s).await.unwrap_err();
    match err {
        GateEnterError::Upstream(e) => assert_eq!(e.message(), "Adicione uma conta para gerar respostas."),
        other => panic!("{other}"),
    }
}

#[tokio::test]
async fn pausa_com_geracao_ativa_recusa() {
    let g = gate(1, 99, 10, 100);
    let s = AbortSignal::new();
    let a = g.enter(kimi(), &s).await.unwrap();
    assert!(!g.pause(a.index(), true));
    a.release();
    assert!(g.pause(a.index(), true));
    assert!(g.pause(a.index(), false));
}

#[tokio::test]
async fn dropping_queued_request_returns_capacity() {
    let gate = gate(1, 1, 1, 5000);
    let signal = AbortSignal::new();
    let active = gate.enter(kimi(), &signal).await.unwrap();
    let mut waiting = Box::pin(gate.enter(kimi(), &signal));
    assert!(futures::poll!(&mut waiting).is_pending());
    assert_eq!(gate.snapshot().queued, 1);
    drop(waiting);
    assert_eq!(gate.snapshot().queued, 0);
    active.release();
    assert!(gate.enter(kimi(), &signal).await.is_ok());
}

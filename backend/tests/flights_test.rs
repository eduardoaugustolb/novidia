use futures::StreamExt;
use novidia_backend::models::ModelId;
use novidia_backend::proxy::config::LiveSetting;
use novidia_backend::proxy::errors::UpstreamError;
use novidia_backend::proxy::flights::*;
use novidia_backend::proxy::gate::Gate;
use novidia_backend::proxy::protocol::Completion;
use novidia_backend::proxy::signal::AbortSignal;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;

fn lease() -> novidia_backend::proxy::gate::GateLease {
    let gate = Gate::new(None, 99, 10, 500, vec![false], Box::new(|_, _| true), None, None);
    let sig = AbortSignal::new();
    // Entra de um gate descartável; o lease mantém o Arc vivo.
    futures::executor::block_on(gate.enter(novidia_backend::models::AnyModel::Playground(ModelId::Kimi), &sig)).unwrap()
}

fn settings(map: HashMap<String, String>) -> SettingsFn {
    Arc::new(move |id: LiveSetting| map.get(id.id()).cloned())
}

#[tokio::test]
async fn single_flight_replica_eventos_para_segundo_leitor() {
    let run: RunFn = Arc::new(|_lease, _model, _payload, _signal, sink, _reset, _queue| {
        Box::pin(async move {
            sink(json!({"delta": 1}));
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            sink(json!({"delta": 2}));
            Ok(Completion::default())
        })
    });
    let flights = Arc::new(Flights::new(run, settings(HashMap::new())));
    let payload = json!({"messages": []});
    let key = flights.key(ModelId::Kimi, &payload);
    assert!(key.starts_with(":moonshotai/kimi-k3.1-pro:"));
    let flight = flights.create(key.clone(), lease(), ModelId::Kimi, payload.clone(), None);
    flights.attach(&flight, true);

    let sig = AbortSignal::new();
    let again = flights.find(&key).expect("voo em andamento");
    assert!(Arc::ptr_eq(&flight, &again));
    flights.attach(&again, true);

    let mut stream = Box::pin(flights.follow(again.clone(), sig));
    let mut got = Vec::new();
    while let Some(item) = stream.next().await {
        got.push(item.unwrap());
    }
    flights.detach(again, &key, true);
    assert_eq!(got, vec![json!({"delta": 1}), json!({"delta": 2})]);
    assert!(flight.completion().is_some());
}

#[tokio::test]
async fn reuso_zero_expira_imediatamente_e_falha_esquece() {
    let mut map = HashMap::new();
    map.insert("PLAYGROUND_FLIGHT_REUSE".to_string(), "0".to_string());
    let run: RunFn = Arc::new(|_l, _m, _p, _s, sink, _r, _q| {
        Box::pin(async move {
            sink(json!({"x": 1}));
            Err(UpstreamError::new(503, "falhou".into()))
        })
    });
    let flights = Arc::new(Flights::new(run, settings(map)));
    let payload = json!({"a": 1});
    let key = flights.key(ModelId::Glm, &payload);
    let flight = flights.create(key.clone(), lease(), ModelId::Glm, payload, None);
    flights.wait(&flight, &AbortSignal::new()).await.unwrap();
    assert_eq!(flight.failure().unwrap().status(), 503);
    assert!(flights.get(&key).is_none(), "voo com falha é esquecido");

    // sucesso com reuso 30s (padrao): resultado fica reutilizavel
    let run2: RunFn = Arc::new(|_l, _m, _p, _s, sink, _r, _q| {
        Box::pin(async move {
            sink(json!({"x": 2}));
            Ok(Completion::default())
        })
    });
    let flights2 = Arc::new(Flights::new(run2, settings(HashMap::new())));
    let key2 = flights2.key(ModelId::Glm, &json!({"a": 2}));
    let f2 = flights2.create(key2.clone(), lease(), ModelId::Glm, json!({"a": 2}), None);
    flights2.wait(&f2, &AbortSignal::new()).await.unwrap();
    assert!(flights2.find(&key2).is_some(), "voo concluido dentro da janela de reuso");
}

#[tokio::test]
async fn abandono_aborta_apos_detach_sem_leitores() {
    let mut map = HashMap::new();
    map.insert("PLAYGROUND_FLIGHT_ABANDON".to_string(), "40".to_string());
    let aborted = Arc::new(std::sync::Mutex::new(false));
    let aborted2 = aborted.clone();
    let run: RunFn = Arc::new(move |_l, _m, _p, signal, _sink, _r, _q| {
        let aborted3 = aborted2.clone();
        Box::pin(async move {
            signal.wait_aborted().await;
            *aborted3.lock().unwrap() = true;
            Err(UpstreamError::new(499, "cancelado".into()))
        })
    });
    let flights = Arc::new(Flights::new(run, settings(map)));
    let key = flights.key(ModelId::Kimi, &json!({"z": 9}));
    let flight = flights.create(key.clone(), lease(), ModelId::Kimi, json!({"z": 9}), None);
    flights.attach(&flight, true);
    flights.detach(flight.clone(), &key, true);
    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    assert!(*aborted.lock().unwrap(), "controller abortado apos abandono");
    assert!(flight.done());
}

#[tokio::test]
async fn wait_aborta_com_499() {
    let run: RunFn = Arc::new(|_l, _m, _p, _s, _sink, _r, _q| {
        Box::pin(async move {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            Ok(Completion::default())
        })
    });
    let flights = Arc::new(Flights::new(run, settings(HashMap::new())));
    let key = flights.key(ModelId::Kimi, &json!({"w": 1}));
    let flight = flights.create(key, lease(), ModelId::Kimi, json!({"w": 1}), None);
    let sig = AbortSignal::new();
    let sig2 = sig.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        sig2.abort();
    });
    let err = flights.wait(&flight, &sig).await.unwrap_err();
    assert_eq!(err.status(), 499);
    flights.close();
}

#[tokio::test]
async fn completed_before_attach_replays_entire_stream() {
    let run: RunFn = Arc::new(|_, _, _, _, sink, _, _| Box::pin(async move {
        sink(json!({"delta": 1}));
        sink(json!({"finish_reason": "stop"}));
        Ok(Completion::default())
    }));
    let flights = Arc::new(Flights::new(run, settings(HashMap::new())));
    let flight = flights.create("fast".into(), lease(), ModelId::Kimi, json!({}), None);
    flights.wait(&flight, &AbortSignal::new()).await.unwrap();
    assert_eq!(flights.active_count(), 0);
    assert_eq!(flights.size(), 1);
    flights.attach(&flight, true);
    let mut stream = Box::pin(flights.follow(flight.clone(), AbortSignal::new()));
    assert_eq!(stream.next().await.unwrap().unwrap(), json!({"delta": 1}));
    assert_eq!(stream.next().await.unwrap().unwrap(), json!({"finish_reason": "stop"}));
    assert!(stream.next().await.is_none());
    flights.detach(flight, "fast", true);
}

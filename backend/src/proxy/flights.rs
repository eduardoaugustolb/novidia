//! Single-flight — port de `backend/proxy/flights.ts`.
//!
//! Uma geração por `modelo + payload`. Quando o cliente estoura o timeout e
//! repete o mesmo pedido, a retentativa se pendura na geração que já está em
//! voo em vez de entrar de novo no fim da fila da NVIDIA. Se o cliente sai
//! sozinho, a geração sobrevive por `PLAYGROUND_FLIGHT_ABANDON` ms.

use crate::models::ModelId;
use crate::proxy::config::{integer, LiveSetting};
use crate::proxy::errors::UpstreamError;
use crate::proxy::gate::GateLease;
use crate::proxy::protocol::Completion;
use crate::proxy::signal::{abort_error, AbortSignal};
use crate::proxy::types::Step;
use futures::Stream;
use serde_json::Value;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

pub type Sink = Arc<dyn Fn(Value) -> bool + Send + Sync>;
pub type Reset = Arc<dyn Fn() + Send + Sync>;
pub type RunFuture = Pin<Box<dyn Future<Output = Result<Completion, UpstreamError>> + Send>>;
pub type RunFn = Arc<
    dyn Fn(std::sync::Arc<GateLease>, ModelId, Value, AbortSignal, Sink, Reset, Option<i64>) -> RunFuture + Send + Sync,
>;
pub type SettingsFn = Arc<dyn Fn(LiveSetting) -> Option<String> + Send + Sync>;

pub const LOG_CAP_BYTES: i64 = 4 * 1024 * 1024;
const MAX_RETAINED_FLIGHTS: usize = 64;

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn js_string_len(s: &str) -> i64 {
    s.encode_utf16().count() as i64
}

fn wyhash36(text: &str) -> String {
    // Bun.hash usa Wyhash; a chave do voo é interna (nunca aparece na saída),
    // então um hash determinístico de 64 bits em base36 basta para a mesma
    // semântica de mapa. SipHash com chaves fixas (0,0).
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    let mut n = hasher.finish();
    if n == 0 {
        return "0".to_string();
    }
    let mut out = String::new();
    while n > 0 {
        let digit = (n % 36) as u8;
        let ch = if digit < 10 { b'0' + digit } else { b'a' + digit - 10 };
        out.push(ch as char);
        n /= 36;
    }
    out.chars().rev().collect()
}

#[derive(Debug)]
pub struct Flight {
    model: ModelId,
    log: Mutex<Vec<Step>>,
    bytes: Mutex<i64>,
    truncated: Mutex<bool>,
    waiters: Arc<Notify>,
    readers: Mutex<i64>,
    streaming: Mutex<i64>,
    done: Mutex<bool>,
    finished_at: Mutex<i64>,
    failure: Mutex<Option<UpstreamError>>,
    completion: Mutex<Option<Completion>>,
    controller: AbortSignal,
    lease: std::sync::Arc<GateLease>,
    expiry: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Flight {
    pub fn model(&self) -> ModelId {
        self.model
    }
    pub fn done(&self) -> bool {
        *self.done.lock().unwrap()
    }
    pub fn failure(&self) -> Option<UpstreamError> {
        self.failure.lock().unwrap().clone()
    }
    pub fn completion(&self) -> Option<Completion> {
        self.completion.lock().unwrap().clone()
    }
    pub fn controller(&self) -> AbortSignal {
        self.controller.clone()
    }
    fn notify(&self) {
        self.waiters.notify_waiters();
    }
    fn cancel_expiry(&self) {
        if let Some(handle) = self.expiry.lock().unwrap().take() {
            handle.abort();
        }
    }
}

pub struct Flights {
    run: RunFn,
    settings: SettingsFn,
    flights: Mutex<HashMap<String, Arc<Flight>>>,
}

impl Flights {
    pub fn new(run: RunFn, settings: SettingsFn) -> Self {
        Flights { run, settings, flights: Mutex::new(HashMap::new()) }
    }

    pub fn with_env_settings(run: RunFn) -> Self {
        Self::new(run, Arc::new(|id| crate::proxy::config::read_environment_setting(id)))
    }

    fn reuse_ms(&self) -> i64 {
        let raw = (self.settings)(LiveSetting::FlightReuse);
        let value: f64 = match raw {
            Some(v) => v.trim().parse::<f64>().unwrap_or(f64::NAN),
            None => 30_000.0,
        };
        if value.is_finite() && value >= 0.0 {
            value as i64
        } else {
            30_000
        }
    }

    fn abandon_ms(&self) -> i64 {
        integer((self.settings)(LiveSetting::FlightAbandon).as_deref(), 120_000)
    }

    pub fn key(&self, model: ModelId, payload: &Value) -> String {
        self.key_scoped(model, payload, "")
    }

    pub fn key_scoped(&self, model: ModelId, payload: &Value, scope: &str) -> String {
        let text = serde_json::to_string(payload).unwrap_or_default();
        format!("{}:{}:{}:{}", scope, model.as_str(), js_string_len(&text), wyhash36(&text))
    }

    fn forget(&self, flight: &Arc<Flight>, key: &str) {
        let mut map = self.flights.lock().unwrap();
        if map.get(key).map(|f| Arc::ptr_eq(f, flight)).unwrap_or(false) {
            map.remove(key);
        }
        drop(map);
        flight.cancel_expiry();
    }

    fn arm(self: &Arc<Self>, flight: Arc<Flight>, key: String, ms: i64) {
        if ms <= 0 {
            self.forget(&flight, &key);
            return;
        }
        // Retenção limitada: sem isso muitos pedidos distintos guardariam logs grandes.
        {
            let mut map = self.flights.lock().unwrap();
            if map.len() > MAX_RETAINED_FLIGHTS {
                let mut finished: Vec<(String, i64)> = map
                    .iter()
                    .filter(|(_, f)| f.done())
                    .map(|(k, f)| (k.clone(), *f.finished_at.lock().unwrap()))
                    .collect();
                finished.sort_by_key(|(_, finished_at)| *finished_at);
                let excess = map.len() - MAX_RETAINED_FLIGHTS;
                for (old_key, _) in finished.iter().take(excess) {
                    map.remove(old_key);
                }
            }
        }
        flight.cancel_expiry();
        let flights_forget = self.clone();
        let flight2 = flight.clone();
        let key2 = key.clone();
        let handle = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(ms as u64)).await;
            flights_forget.forget(&flight2, &key2);
        });
        *flight.expiry.lock().unwrap() = Some(handle);
    }

    pub fn create(
        self: &Arc<Self>,
        key: String,
        lease: GateLease,
        model: ModelId,
        payload: Value,
        queue_ms: Option<i64>,
    ) -> Arc<Flight> {
        let lease = std::sync::Arc::new(lease);
        let flight = Arc::new(Flight {
            model,
            log: Mutex::new(Vec::new()),
            bytes: Mutex::new(0),
            truncated: Mutex::new(false),
            waiters: Arc::new(Notify::new()),
            readers: Mutex::new(0),
            streaming: Mutex::new(0),
            done: Mutex::new(false),
            finished_at: Mutex::new(0),
            failure: Mutex::new(None),
            completion: Mutex::new(None),
            controller: AbortSignal::new(),
            lease: lease.clone(),
            expiry: Mutex::new(None),
        });
        self.flights.lock().unwrap().insert(key.clone(), flight.clone());

        let run = self.run.clone();
        let sink_flight = flight.clone();
        let flights_self = self.clone();
        let key_clone = key.clone();
        let controller = flight.controller.clone();
        tokio::spawn(async move {
            let sink: Sink = {
                let flight = sink_flight.clone();
                let flights2 = flights_self.clone();
                let key3 = key_clone.clone();
                Arc::new(move |event: Value| {
                    if !*flight.truncated.lock().unwrap() {
                        let len = js_string_len(&serde_json::to_string(&event).unwrap_or_default());
                        let mut bytes = flight.bytes.lock().unwrap();
                        *bytes += len;
                        if *bytes > LOG_CAP_BYTES {
                            // Sem espaço para replicar: quem chegar depois abre a própria geração.
                            *flight.truncated.lock().unwrap() = true;
                            flights2.forget(&flight, &key3);
                        }
                    }
                    // O produtor pode iniciar antes do primeiro attach ou durante uma reconexão.
                    if !*flight.truncated.lock().unwrap() || *flight.readers.lock().unwrap() > 0 {
                        flight.log.lock().unwrap().push(Step::Event { event });
                    }
                    flight.notify();
                    // Sem ninguém consumindo em streaming a resposta ainda pode ser refeita.
                    *flight.streaming.lock().unwrap() > 0
                })
            };
            let reset: Reset = {
                let flight = sink_flight.clone();
                Arc::new(move || {
                    // Nova tentativa: descarta o que sobrou da anterior para quem chegar depois.
                    flight.log.lock().unwrap().clear();
                    *flight.bytes.lock().unwrap() = 0;
                    *flight.truncated.lock().unwrap() = false;
                    flight.notify();
                })
            };
            let result = run(lease.clone(), model, payload, controller, sink, reset, queue_ms).await;
            match result {
                Ok(completion) => {
                    *sink_flight.completion.lock().unwrap() = Some(completion);
                }
                Err(error) => {
                    *sink_flight.failure.lock().unwrap() = Some(error);
                }
            }
            *sink_flight.finished_at.lock().unwrap() = now_ms();
            *sink_flight.done.lock().unwrap() = true;
            sink_flight.notify();
            if sink_flight.failure.lock().unwrap().is_some() {
                flights_self.forget(&sink_flight, &key_clone);
            } else {
                let reuse = flights_self.reuse_ms();
                flights_self.arm(sink_flight.clone(), key_clone.clone(), reuse);
            }
        });
        flight
    }

    pub fn attach(&self, flight: &Flight, streaming: bool) {
        if *flight.readers.lock().unwrap() == 0 && !flight.done() {
            // Alguém voltou antes do abandono: a geração não é mais descartada.
            flight.cancel_expiry();
        }
        *flight.readers.lock().unwrap() += 1;
        if streaming {
            *flight.streaming.lock().unwrap() += 1;
        }
    }

    pub fn detach(self: &Arc<Self>, flight: Arc<Flight>, key: &str, streaming: bool) {
        {
            let mut readers = flight.readers.lock().unwrap();
            *readers = (*readers - 1).max(0);
        }
        if streaming {
            let mut s = flight.streaming.lock().unwrap();
            *s = (*s - 1).max(0);
        }
        if *flight.readers.lock().unwrap() > 0 || flight.done() {
            return;
        }
        // Cliente foi embora: mantém a geração viva pelo tempo da retentativa.
        flight.cancel_expiry();
        let abandon = self.abandon_ms();
        let controller = flight.controller.clone();
        let handle = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(abandon as u64)).await;
            controller.abort();
        });
        *flight.expiry.lock().unwrap() = Some(handle);
        let _ = key;
    }

    /// Replica o log da geração e acompanha os eventos novos.
    pub fn follow(self: &Arc<Self>, flight: Arc<Flight>, signal: AbortSignal) -> impl Stream<Item = Result<Value, UpstreamError>> + Send {
        let state = FollowState { flight, signal, cursor: 0 };
        futures::stream::unfold(state, |mut st| async move {
            loop {
                let waiters = st.flight.waiters.clone();
                let notified = waiters.notified();
                tokio::pin!(notified);
                let _ = notified.as_mut().enable();
                // Read done first so completion cannot hide the final event.
                let done = st.flight.done();
                let next_event = {
                    let log = st.flight.log.lock().unwrap();
                    if st.cursor < log.len() {
                        match &log[st.cursor] {
                            Step::Event { event } => Some(event.clone()),
                            _ => None,
                        }
                    } else {
                        None
                    }
                };
                if let Some(event) = next_event {
                    st.cursor += 1;
                    return Some((Ok(event), st));
                }
                if let Some(failure) = st.flight.failure() {
                    return Some((Err(failure), st));
                }
                if done {
                    return None;
                }
                if st.signal.aborted() {
                    return Some((Err(abort_error(&st.signal)), st));
                }
                tokio::select! {
                    biased;
                    () = st.signal.wait_aborted() => {
                        return Some((Err(abort_error(&st.signal)), st));
                    }
                    _ = &mut notified => {}
                }
            }
        })
    }

    /// Espera o fim de um voo sem streaming (resposta JSON).
    pub async fn wait(&self, flight: &Flight, signal: &AbortSignal) -> Result<(), UpstreamError> {
        loop {
            let notified = flight.waiters.notified();
            tokio::pin!(notified);
            let _ = notified.as_mut().enable();
            if flight.done() {
                return Ok(());
            }
            if signal.aborted() {
                return Err(UpstreamError::new(499, "O cliente cancelou a requisição.".to_string()));
            }
            tokio::select! {
                biased;
                () = signal.wait_aborted() => {
                    return Err(UpstreamError::new(499, "O cliente cancelou a requisição.".to_string()));
                }
                _ = &mut notified => {}
            }
        }
    }

    /// Aborta os voos em andamento de uma conta do gate (botão Parar do
    /// painel). Retorna quantos voos foram abortados.
    pub fn abort_for_index(&self, index: usize, reason: UpstreamError) -> usize {
        let flights: Vec<Arc<Flight>> = self.flights.lock().unwrap().values().cloned().collect();
        let mut aborted = 0;
        for flight in flights {
            if !flight.done() && flight.lease.index() == index {
                flight.controller.abort_with(Some(reason.clone()));
                aborted += 1;
            }
        }
        aborted
    }

    pub fn find(&self, key: &str) -> Option<Arc<Flight>> {
        let flight = self.flights.lock().unwrap().get(key).cloned()?;
        if flight.done() && now_ms() - *flight.finished_at.lock().unwrap() >= self.reuse_ms() {
            self.forget(&flight, key);
            return None;
        }
        Some(flight)
    }

    pub fn get(&self, key: &str) -> Option<Arc<Flight>> {
        self.flights.lock().unwrap().get(key).cloned()
    }

    pub fn active_count(&self) -> usize {
        self.flights.lock().unwrap().values().filter(|flight| !flight.done()).count()
    }

    pub fn size(&self) -> usize {
        self.flights.lock().unwrap().len()
    }

    pub fn close(&self) {
        let flights: Vec<Arc<Flight>> = self.flights.lock().unwrap().values().cloned().collect();
        for flight in &flights {
            flight.cancel_expiry();
            flight.controller.abort();
        }
        self.flights.lock().unwrap().clear();
    }
}

struct FollowState {
    flight: Arc<Flight>,
    signal: AbortSignal,
    cursor: usize,
}

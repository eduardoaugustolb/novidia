//! Semáforo com fila, cooldown por conta e troca automática em falhas —
//! port de `backend/proxy/gate.ts`.
//!
//! Não há intervalo mínimo entre requisições: em uso normal `enter` resolve
//! sem esperar. Um 429/529 coloca apenas a conexão atingida em cooldown, e
//! falhas de navegador/timeout degradam suavemente o perfil sem travar os
//! demais.

use crate::models::{AnyModel, ModelId};
use crate::proxy::config::{default_transport_order, TransportMode, TransportOrder};
use crate::proxy::errors::{BusyError, FailureKind, ModelCircuitError, UpstreamError};
use crate::proxy::signal::{abort_error, sleep_ms, AbortSignal};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

pub const MODEL_COOLDOWN_MS: i64 = 15_000;

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[derive(Debug, Clone)]
struct Rating {
    success: f64,
    latency: Option<f64>,
    ms_per_token: Option<f64>,
    last_picked: i64,
}

#[derive(Debug)]
struct AccountState {
    active: i64,
    per_model: HashMap<AnyModel, i64>,
    paused: bool,
    exclusive: bool,
    tier: i32,
    latency: Option<f64>,
    ratings: HashMap<AnyModel, Rating>,
    revision: i64,
    until: i64,
    degraded_until: i64,
    failures: i64,
}

#[derive(Debug)]
struct Circuit {
    failed_at: i64,
    until: i64,
    probing: bool,
}

#[derive(Debug)]
pub enum GateEnterError {
    Upstream(UpstreamError),
    Busy(BusyError),
}

impl std::fmt::Display for GateEnterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GateEnterError::Upstream(e) => write!(f, "{}", e.message()),
            GateEnterError::Busy(e) => write!(f, "{}", e.message()),
        }
    }
}
impl std::error::Error for GateEnterError {}

impl From<UpstreamError> for GateEnterError {
    fn from(e: UpstreamError) -> Self {
        GateEnterError::Upstream(e)
    }
}
impl From<BusyError> for GateEnterError {
    fn from(e: BusyError) -> Self {
        GateEnterError::Busy(e)
    }
}
impl From<ModelCircuitError> for GateEnterError {
    fn from(e: ModelCircuitError) -> Self {
        GateEnterError::Upstream(e.into_upstream())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct GateLimits {
    pub concurrency: Option<i64>,
    pub per_model: i64,
    pub per_account: Option<i64>,
    pub queue: i64,
    pub queue_timeout_ms: i64,
}

#[derive(Debug, Serialize)]
pub struct GateAccountSnapshot {
    pub in_flight: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<i64>,
    pub available: bool,
}

#[derive(Debug, Serialize)]
pub struct GateSnapshot {
    pub queued: i64,
    pub cooldown_ms: i64,
    pub accounts: Vec<GateAccountSnapshot>,
}

struct Inner {
    active: i64,
    accounts: Vec<AccountState>,
    circuits: HashMap<AnyModel, Arc<Mutex<Circuit>>>,
    next: usize,
    picks: HashMap<AnyModel, i64>,
    queue_size: i64,
    retiring: HashSet<usize>,
    total: Option<i64>,
    per_model_limit: i64,
    capacity: i64,
    max_wait_ms: i64,
    account_concurrency: Option<i64>,
    order: TransportOrder,
    mode: TransportMode,
}

pub struct Gate {
    inner: Mutex<Inner>,
    notify: Arc<Notify>,
    supports: Box<dyn Fn(usize, AnyModel) -> bool + Send + Sync>,
    retired: Option<Box<dyn Fn(usize) + Send + Sync>>,
}

pub struct GateLease {
    gate: Arc<Gate>,
    model: AnyModel,
    state: Mutex<LeaseState>,
    recovery_probe: bool,
    circuit: Option<Arc<Mutex<Circuit>>>,
}

struct LeaseState {
    current: usize,
    released: bool,
}

impl std::fmt::Debug for GateLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let st = self.state.lock().unwrap();
        f.debug_struct("GateLease")
            .field("index", &st.current)
            .field("released", &st.released)
            .field("recovery_probe", &self.recovery_probe)
            .finish()
    }
}

impl GateLease {
    pub fn index(&self) -> usize {
        self.state.lock().unwrap().current
    }
    pub fn recovery_probe(&self) -> bool {
        self.recovery_probe
    }

    pub fn switch_account(&self, exclude: &HashSet<usize>, prefer_tier: Option<i32>, only_tier: bool) -> Option<usize> {
        {
            let st = self.state.lock().unwrap();
            if st.released || self.recovery_probe {
                return None;
            }
        }
        if self.gate.circuit_error_for(self.model, CircuitPhase::Active).is_some() {
            return None;
        }
        let from = self.index();
        let next = self.gate.transfer_slot(from, self.model, exclude, prefer_tier, only_tier)?;
        let mut st = self.state.lock().unwrap();
        if !st.released {
            st.current = next;
        }
        Some(next)
    }

    pub fn release(&self) {
        let (current, was_recovery) = {
            let mut st = self.state.lock().unwrap();
            if st.released {
                return;
            }
            st.released = true;
            (st.current, self.recovery_probe)
        };
        if was_recovery {
            if let Some(circuit) = &self.circuit {
                circuit.lock().unwrap().probing = false;
            }
        }
        self.gate.release_slot(current, self.model);
    }
}

impl Drop for GateLease {
    fn drop(&mut self) {
        self.release();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitPhase {
    Dispatch,
    Active,
    Probe,
}

impl Gate {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        total: Option<i64>,
        per_model_limit: i64,
        capacity: i64,
        max_wait_ms: i64,
        exclusive: Vec<bool>,
        supports: Box<dyn Fn(usize, AnyModel) -> bool + Send + Sync>,
        account_concurrency: Option<i64>,
        retired: Option<Box<dyn Fn(usize) + Send + Sync>>,
    ) -> Arc<Gate> {
        let accounts = exclusive
            .into_iter()
            .map(|ex| AccountState {
                active: 0,
                per_model: HashMap::new(),
                paused: false,
                exclusive: ex,
                tier: if ex { 1 } else { 0 },
                latency: None,
                ratings: HashMap::new(),
                revision: 0,
                until: 0,
                degraded_until: 0,
                failures: 0,
            })
            .collect();
        Arc::new(Gate {
            inner: Mutex::new(Inner {
                active: 0,
                accounts,
                circuits: HashMap::new(),
                next: 0,
                picks: HashMap::new(),
                queue_size: 0,
                retiring: HashSet::new(),
                total,
                per_model_limit,
                capacity,
                max_wait_ms,
                account_concurrency,
                order: default_transport_order(),
                mode: TransportMode::Both,
            }),
            notify: Arc::new(Notify::new()),
            supports,
            retired,
        })
    }

    fn wake(&self) {
        self.notify.notify_waiters();
    }

    pub fn add(&self, tier: i32) {
        let mut inner = self.inner.lock().unwrap();
        inner.accounts.push(AccountState {
            active: 0,
            per_model: HashMap::new(),
            paused: false,
            exclusive: tier == 1,
            tier,
            latency: None,
            ratings: HashMap::new(),
            revision: 0,
            until: 0,
            degraded_until: 0,
            failures: 0,
        });
        drop(inner);
        self.wake();
    }

    pub fn pause(&self, index: usize, paused: bool) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let Some(account) = inner.accounts.get_mut(index) else { return true };
        if paused && account.active > 0 {
            return false;
        }
        account.paused = paused;
        drop(inner);
        self.wake();
        true
    }

    /// Tira a conta do rodízio sem interromper nada. Devolve `true` quando
    /// ela já está livre; com geração em andamento, avisa no `release`.
    pub fn retire(&self, index: usize) -> bool {
        let free = {
            let mut inner = self.inner.lock().unwrap();
            let Some(account) = inner.accounts.get_mut(index) else { return true };
            account.paused = true;
            let free = account.active == 0;
            if !free {
                inner.retiring.insert(index);
            }
            free
        };
        self.wake();
        free
    }

    fn capacity_limit(inner: &Inner) -> i64 {
        inner
            .total
            .unwrap_or_else(|| (inner.accounts.len() as i64 * inner.account_concurrency.unwrap_or(1)).max(2))
    }

    pub fn limits(&self) -> (i64, Option<i64>, i64, Option<i64>, i64, i64) {
        let inner = self.inner.lock().unwrap();
        (
            Self::capacity_limit(&inner),
            inner.total,
            inner.per_model_limit,
            inner.account_concurrency,
            inner.capacity,
            inner.max_wait_ms,
        )
    }

    pub fn configure(&self, limits: GateLimits, order: TransportOrder, mode: TransportMode) {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.total = limits.concurrency;
            inner.per_model_limit = limits.per_model;
            inner.account_concurrency = limits.per_account;
            inner.capacity = limits.queue;
            inner.max_wait_ms = limits.queue_timeout_ms;
            inner.order = order;
            inner.mode = mode;
        }
        self.wake();
    }

    pub fn transport_enabled(&self, api: bool) -> bool {
        let mode = self.inner.lock().unwrap().mode;
        mode == TransportMode::Both || mode == if api { TransportMode::Api } else { TransportMode::Playground }
    }

    fn account_limit(inner: &Inner, index: usize) -> i64 {
        if let Some(c) = inner.account_concurrency {
            return c;
        }
        if inner.accounts.len() == 1 && !inner.accounts[index].exclusive {
            i64::MAX
        } else {
            1
        }
    }

    fn has_slot(&self, inner: &Inner, index: usize, model: AnyModel) -> bool {
        let account = &inner.accounts[index];
        !account.paused
            && now_ms() >= account.until
            && Self::transport_enabled_in(inner, account.tier == 1)
            && (self.supports)(index, model)
            && account.active < Self::account_limit(inner, index)
            && account.per_model.get(&model).copied().unwrap_or(0) < inner.per_model_limit
    }

    fn transport_enabled_in(inner: &Inner, api: bool) -> bool {
        inner.mode == TransportMode::Both || inner.mode == if api { TransportMode::Api } else { TransportMode::Playground }
    }

    fn pick(inner: &Inner, candidates: &[usize], model: AnyModel) -> usize {
        if candidates.len() == 1 {
            return candidates[0];
        }
        if let Some(untried) = candidates.iter().find(|i| !inner.accounts[**i].ratings.contains_key(&model)) {
            return *untried;
        }
        let mut best = candidates[0];
        let mut best_score = -1.0f64;
        let mut oldest = best;
        let mut oldest_pick = i64::MAX;
        let mut total_ms_per_token = 0.0f64;
        let mut throughput_samples = 0i64;
        for index in candidates {
            if let Some(mpt) = inner.accounts[*index].ratings.get(&model).and_then(|r| r.ms_per_token) {
                total_ms_per_token += mpt;
                throughput_samples += 1;
            }
        }
        let fallback_ms_per_token =
            if throughput_samples > 0 { total_ms_per_token / throughput_samples as f64 } else { 0.0 };
        for index in candidates {
            let account = &inner.accounts[*index];
            let rating = account.ratings.get(&model);
            let last_picked = rating.map(|r| r.last_picked).unwrap_or(0);
            if last_picked < oldest_pick {
                oldest = *index;
                oldest_pick = last_picked;
            }
            let Some(rating) = rating else { continue };
            // Estima o tempo de uma resposta de referência de 128 tokens.
            let score = match rating.latency {
                None => 0.0,
                Some(lat) => {
                    rating.success
                        / (lat.max(1.0) + 128.0 * rating.ms_per_token.unwrap_or(fallback_ms_per_token))
                        / (1.0 + account.active as f64)
                }
            };
            if score > best_score {
                best_score = score;
                best = *index;
            }
        }
        let picks = inner.picks.get(&model).copied().unwrap_or(0);
        // Volta a medir origens pouco usadas quando há vagas para escolher.
        if picks - oldest_pick >= 8 * candidates.len() as i64 {
            return oldest;
        }
        best
    }

    fn mark_picked(inner: &mut Inner, index: usize, model: AnyModel) {
        let picks = inner.picks.get(&model).copied().unwrap_or(0) + 1;
        inner.picks.insert(model, picks);
        let rating = inner.accounts[index].ratings.entry(model).or_insert(Rating {
            success: 1.0,
            latency: None,
            ms_per_token: None,
            last_picked: 0,
        });
        rating.last_picked = picks;
    }

    fn find_available_account(
        &self,
        inner: &Inner,
        model: AnyModel,
        exclude: Option<&HashSet<usize>>,
        preferred_tiers: Option<&[Option<i32>]>,
        ignore_global_limit: bool,
    ) -> i64 {
        if !ignore_global_limit && inner.active >= Self::capacity_limit(inner) {
            return -1;
        }
        if inner.accounts.is_empty() {
            return -1;
        }
        let now = now_ms();
        let default_tiers: [Option<i32>; 2] = match inner.order {
            TransportOrder::Balanced => [None, None],
            TransportOrder::Api => [Some(1), Some(0)],
            TransportOrder::Playground => [Some(0), Some(1)],
        };
        let tiers: &[Option<i32>] = preferred_tiers.unwrap_or(&default_tiers);
        for healthy_only in [true, false] {
            for tier in tiers {
                let mut candidates: Vec<usize> = Vec::new();
                for offset in 0..inner.accounts.len() {
                    let index = (inner.next + offset) % inner.accounts.len();
                    if exclude.map(|e| e.contains(&index)).unwrap_or(false) {
                        continue;
                    }
                    let account = &inner.accounts[index];
                    if healthy_only && now < account.degraded_until {
                        continue;
                    }
                    if tier.map(|t| account.tier == t).unwrap_or(true) && self.has_slot(inner, index, model) {
                        candidates.push(index);
                    }
                }
                if !candidates.is_empty() {
                    return Self::pick(inner, &candidates, model) as i64;
                }
            }
        }
        -1
    }

    pub fn revision(&self, index: usize) -> i64 {
        self.inner.lock().unwrap().accounts[index].revision
    }

    pub fn reset_account(&self, index: usize) {
        {
            let mut inner = self.inner.lock().unwrap();
            let account = &mut inner.accounts[index];
            account.revision += 1;
            account.ratings.clear();
            account.latency = None;
            account.failures = 0;
            account.until = 0;
            account.degraded_until = 0;
        }
        self.wake();
    }

    pub fn record(&self, index: usize, model: AnyModel, ms: Option<f64>, ms_per_token: Option<f64>) {
        let mut inner = self.inner.lock().unwrap();
        let account = &mut inner.accounts[index];
        let rating = account.ratings.entry(model).or_insert(Rating {
            success: 1.0,
            latency: None,
            ms_per_token: None,
            last_picked: 0,
        });
        rating.success = rating.success * 0.8 + if ms.is_none() { 0.0 } else { 0.2 };
        if let Some(ms) = ms {
            rating.latency = Some(rating.latency.map(|l| l * 0.7 + ms * 0.3).unwrap_or(ms));
            account.latency = Some(account.latency.map(|l| l * 0.7 + ms * 0.3).unwrap_or(ms));
            account.failures = 0;
            account.degraded_until = 0;
        }
        if let Some(mpt) = ms_per_token {
            rating.ms_per_token = Some(rating.ms_per_token.map(|l| l * 0.7 + mpt * 0.3).unwrap_or(mpt));
        }
    }

    /// Degrada suavemente uma conta após falha não-rate-limit.
    pub fn penalize(&self, index: usize, failure: FailureKind) {
        let mut inner = self.inner.lock().unwrap();
        let Some(account) = inner.accounts.get_mut(index) else { return };
        account.failures += 1;
        let penalty = if matches!(failure, FailureKind::Auth | FailureKind::Consent) {
            (15_000 * account.failures).min(60_000)
        } else {
            (5_000 * account.failures).min(30_000)
        };
        account.degraded_until = account.degraded_until.max(now_ms() + penalty);
    }

    pub fn circuit_error_for(&self, model: AnyModel, phase: CircuitPhase) -> Option<ModelCircuitError> {
        let circuit = self.inner.lock().unwrap().circuits.get(&model).cloned()?;
        let (until, probing) = {
            let c = circuit.lock().unwrap();
            (c.until, c.probing)
        };
        if until == 0 || phase == CircuitPhase::Probe {
            return None;
        }
        let remaining = until - now_ms();
        if remaining > 0 || probing || phase == CircuitPhase::Active {
            return Some(ModelCircuitError::new(((remaining as f64) / 1000.0).ceil().max(1.0) as i64));
        }
        None
    }

    pub fn circuit_error(&self, model: AnyModel) -> Option<ModelCircuitError> {
        self.circuit_error_for(model, CircuitPhase::Dispatch)
    }

    pub fn record_model_outcome(&self, model: AnyModel, ok: bool, recovery_probe: bool) {
        let mut inner = self.inner.lock().unwrap();
        let now = now_ms();
        let existing = inner.circuits.get(&model).cloned();
        if ok {
            let remove = recovery_probe
                || existing.is_none()
                || existing
                    .as_ref()
                    .map(|c| c.lock().unwrap().until == 0)
                    .unwrap_or(true);
            if remove {
                inner.circuits.remove(&model);
            }
            return;
        }
        match existing {
            Some(circuit) => {
                let mut c = circuit.lock().unwrap();
                if recovery_probe || (c.until == 0 && now - c.failed_at <= MODEL_COOLDOWN_MS) {
                    c.until = now + MODEL_COOLDOWN_MS;
                    drop(c);
                    drop(inner);
                    self.wake();
                    return;
                }
                if c.until != 0 {
                    return;
                }
                c.failed_at = now;
            }
            None => {
                inner.circuits.insert(
                    model,
                    Arc::new(Mutex::new(Circuit { failed_at: now, until: 0, probing: false })),
                );
            }
        }
    }

    /// Consulta somente-leitura usada pelo orquestrador.
    pub fn has_available_slot(&self, model: AnyModel) -> bool {
        let inner = self.inner.lock().unwrap();
        if inner.active >= Self::capacity_limit(&inner) {
            return false;
        }
        // circuito inline (mesmo guard): dispatch bloqueia se aberto/probing
        if let Some(circuit) = inner.circuits.get(&model) {
            let c = circuit.lock().unwrap();
            if c.until != 0 && (c.until - now_ms() > 0 || c.probing) {
                return false;
            }
        }
        (0..inner.accounts.len()).any(|i| self.has_slot(&inner, i, model))
    }

    pub fn snapshot(&self) -> GateSnapshot {
        let inner = self.inner.lock().unwrap();
        let cooldown_ms = Self::cooldown_left(&self, &inner, None);
        let can_dispatch = inner.active < Self::capacity_limit(&inner);
        let accounts = inner
            .accounts
            .iter()
            .enumerate()
            .map(|(index, account)| {
                let available = can_dispatch
                    && ModelId::all()
                        .iter()
                        .any(|m| self.has_slot(&inner, index, AnyModel::Playground(*m)));
                GateAccountSnapshot {
                    in_flight: account.active,
                    latency_ms: account.latency.map(|l| l.round() as i64),
                    available,
                }
            })
            .collect();
        GateSnapshot { queued: inner.queue_size, cooldown_ms, accounts }
    }

    fn soonest_cooldown_left(&self, inner: &Inner) -> i64 {
        let now = now_ms();
        let mut soonest = i64::MAX;
        for account in &inner.accounts {
            if account.paused || !Self::transport_enabled_in(inner, account.tier == 1) {
                continue;
            }
            let left = account.until - now;
            if left > 0 && left < soonest {
                soonest = left;
            }
        }
        if soonest == i64::MAX { 0 } else { soonest }
    }

    fn cooldown_left(&self, inner: &Inner, model: Option<AnyModel>) -> i64 {
        let now = now_ms();
        let mut active_enabled = 0i64;
        let mut soonest = i64::MAX;
        for (index, account) in inner.accounts.iter().enumerate() {
            if account.paused || !Self::transport_enabled_in(inner, account.tier == 1) {
                continue;
            }
            if let Some(m) = model {
                if !(self.supports)(index, m) {
                    continue;
                }
            }
            active_enabled += 1;
            let left = account.until - now;
            if left <= 0 {
                return 0;
            }
            if left < soonest {
                soonest = left;
            }
        }
        if active_enabled > 0 && soonest != i64::MAX { soonest } else { 0 }
    }

    fn account_left(&self, inner: &Inner, index: usize) -> i64 {
        (inner.accounts.get(index).map(|a| a.until).unwrap_or(0) - now_ms()).max(0)
    }

    pub fn cooldown(&self, ms: i64, index: Option<usize>) {
        let until = now_ms() + ms;
        let soonest = {
            let mut inner = self.inner.lock().unwrap();
            match index {
                None => {
                    for account in &mut inner.accounts {
                        account.until = account.until.max(until);
                    }
                }
                Some(i) => {
                    if let Some(account) = inner.accounts.get_mut(i) {
                        account.until = account.until.max(until);
                    }
                }
            }
            self.soonest_cooldown_left(&inner)
        };
        if soonest > 0 {
            // Desperta waiters assim que a primeira conta sair do cooldown.
            let notify = self.notify.clone();
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis((soonest + 1) as u64)).await;
                notify.notify_waiters();
            });
        }
        self.wake();
    }

    pub fn retry_after(&self) -> i64 {
        let inner = self.inner.lock().unwrap();
        (((Self::cooldown_left(&self, &inner, None) as f64) / 1000.0).ceil() as i64).max(1)
    }

    pub async fn wait_for_cooldown(&self, signal: &AbortSignal, index: Option<usize>) -> Result<(), UpstreamError> {
        loop {
            let left = {
                let inner = self.inner.lock().unwrap();
                match index {
                    None => self.soonest_cooldown_left(&inner),
                    Some(i) => self.account_left(&inner, i),
                }
            };
            if left <= 0 {
                return Ok(());
            }
            sleep_ms(left.min(2_147_483_647), signal).await?;
        }
    }

    fn transfer_slot(
        &self,
        from_index: usize,
        model: AnyModel,
        exclude: &HashSet<usize>,
        prefer_tier: Option<i32>,
        only_tier: bool,
    ) -> Option<usize> {
        let preferred: Option<Vec<Option<i32>>> = prefer_tier.map(|t| {
            if only_tier {
                vec![Some(t)]
            } else if t == 1 {
                vec![Some(1), Some(0)]
            } else {
                vec![Some(0), Some(1)]
            }
        });
        let mut retired_now: Option<usize> = None;
        let result = {
            let mut inner = self.inner.lock().unwrap();
            let found = self.find_available_account(&inner, model, Some(exclude), preferred.as_ref().map(|p| &p[..]), true);
            if found == -1 || found as usize == from_index {
                return None;
            }
            let next_index = found as usize;
            {
                let active_after = {
                    let current = &mut inner.accounts[from_index];
                    current.active = (current.active - 1).max(0);
                    let pm = current.per_model.get(&model).copied().unwrap_or(1);
                    current.per_model.insert(model, (pm - 1).max(0));
                    current.active
                };
                if inner.retiring.remove(&from_index) && active_after == 0 {
                    retired_now = Some(from_index);
                }
            }
            inner.next = (next_index + 1) % inner.accounts.len();
            Self::mark_picked(&mut inner, next_index, model);
            let next = &mut inner.accounts[next_index];
            next.active += 1;
            let pm = next.per_model.get(&model).copied().unwrap_or(0);
            next.per_model.insert(model, pm + 1);
            next_index
        };
        if let (Some(idx), Some(retired)) = (retired_now, &self.retired) {
            retired(idx);
        }
        self.wake();
        Some(result)
    }

    fn release_slot(&self, index: usize, model: AnyModel) {
        let mut retired_now: Option<usize> = None;
        {
            let mut inner = self.inner.lock().unwrap();
            inner.active = (inner.active - 1).max(0);
            let mut active_after = None;
            if let Some(account) = inner.accounts.get_mut(index) {
                account.active = (account.active - 1).max(0);
                let pm = account.per_model.get(&model).copied().unwrap_or(1);
                account.per_model.insert(model, (pm - 1).max(0));
                active_after = Some(account.active);
            }
            if let Some(active) = active_after {
                if inner.retiring.remove(&index) && active == 0 {
                    retired_now = Some(index);
                }
            }
        }
        if let (Some(idx), Some(retired)) = (retired_now, &self.retired) {
            retired(idx);
        }
        self.wake();
    }

    pub async fn enter(self: &Arc<Self>, model: AnyModel, signal: &AbortSignal) -> Result<GateLease, GateEnterError> {
        let deadline = now_ms() + self.inner.lock().unwrap().max_wait_ms;
        let mut queued = false;
        let index: usize = loop {
            if signal.aborted() {
                if queued {
                    self.inner.lock().unwrap().queue_size -= 1;
                }
                return Err(abort_error(signal).into());
            }
            {
                let (is_empty, mode_mismatch) = {
                    let inner = self.inner.lock().unwrap();
                    let mismatch = inner.mode != TransportMode::Both
                        && !inner.accounts.iter().enumerate().any(|(idx, account)| {
                            Self::transport_enabled_in(&inner, account.tier == 1) && (self.supports)(idx, model)
                        });
                    (inner.accounts.is_empty(), mismatch)
                };
                if is_empty {
                    if queued {
                        self.inner.lock().unwrap().queue_size -= 1;
                    }
                    return Err(UpstreamError::new(503, "Adicione uma conta para gerar respostas.".to_string()).into());
                }
                if mode_mismatch {
                    if queued {
                        self.inner.lock().unwrap().queue_size -= 1;
                    }
                    return Err(
                        UpstreamError::new(503, "A origem selecionada não oferece este modelo.".to_string()).into(),
                    );
                }
                if let Some(err) = self.circuit_error(model) {
                    if queued {
                        self.inner.lock().unwrap().queue_size -= 1;
                    }
                    return Err(err.into());
                }
                let found = {
                    let inner = self.inner.lock().unwrap();
                    self.find_available_account(&inner, model, None, None, false)
                };
                if found != -1 {
                    break found as usize;
                }
                let (cooldown, remaining, retry_after, queue_size, capacity) = {
                    let inner = self.inner.lock().unwrap();
                    (
                        Self::cooldown_left(&self, &inner, Some(model)),
                        deadline - now_ms(),
                        ((Self::cooldown_left(&self, &inner, None) as f64) / 1000.0).ceil().max(1.0) as i64,
                        inner.queue_size,
                        inner.capacity,
                    )
                };
                if cooldown > 0 && cooldown >= remaining {
                    if queued {
                        self.inner.lock().unwrap().queue_size -= 1;
                    }
                    return Err(BusyError::new((cooldown + 999) / 1000, "As origens deste modelo estão em cooldown.").into());
                }
                if now_ms() >= deadline {
                    if queued {
                        self.inner.lock().unwrap().queue_size -= 1;
                    }
                    return Err(BusyError::new(retry_after, "O Playground não atendeu a requisição dentro do tempo da fila.").into());
                }
                if queue_size >= capacity {
                    if queued {
                        self.inner.lock().unwrap().queue_size -= 1;
                    }
                    return Err(BusyError::new(retry_after, "O Playground está com a fila cheia.").into());
                }
                if !queued {
                    self.inner.lock().unwrap().queue_size += 1;
                    queued = true;
                }
                let wait_ms = if cooldown > 0 { cooldown } else { remaining };
                let notified = self.notify.notified();
                tokio::pin!(notified);
                let _ = notified.as_mut().enable();
                tokio::select! {
                    biased;
                    () = signal.wait_aborted() => {
                        self.inner.lock().unwrap().queue_size -= 1;
                        queued = false;
                        return Err(abort_error(signal).into());
                    }
                    _ = &mut notified => {}
                    _ = tokio::time::sleep(std::time::Duration::from_millis(wait_ms.max(0) as u64)) => {
                        if now_ms() >= deadline {
                            self.inner.lock().unwrap().queue_size -= 1;
                            return Err(BusyError::new(self.retry_after().max(0), "O Playground não atendeu a requisição dentro do tempo da fila.").into());
                        }
                    }
                }
                continue;
            }
        };
        if queued {
            self.inner.lock().unwrap().queue_size -= 1;
        }

        let circuit = self.inner.lock().unwrap().circuits.get(&model).cloned();
        let recovery_probe = circuit.as_ref().map(|c| c.lock().unwrap().until != 0).unwrap_or(false);
        if recovery_probe {
            if let Some(c) = &circuit {
                c.lock().unwrap().probing = true;
            }
        }
        {
            let mut inner = self.inner.lock().unwrap();
            inner.next = (index + 1) % inner.accounts.len();
            Self::mark_picked(&mut inner, index, model);
            inner.active += 1;
            let account = &mut inner.accounts[index];
            account.active += 1;
            let pm = account.per_model.get(&model).copied().unwrap_or(0);
            account.per_model.insert(model, pm + 1);
        }
        Ok(GateLease {
            gate: self.clone(),
            model,
            state: Mutex::new(LeaseState { current: index, released: false }),
            recovery_probe,
            circuit,
        })
    }
}

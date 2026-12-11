//! Tipos do orquestrador — port dos tipos de `backend/proxy/orchestrator.ts`.

use crate::models::ModelId;
use serde::{Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OrchestratorStrategy {
    Balanced,
    Fastest,
    Reliable,
}

impl OrchestratorStrategy {
    pub fn as_str(&self) -> &'static str {
        match self {
            OrchestratorStrategy::Balanced => "balanced",
            OrchestratorStrategy::Fastest => "fastest",
            OrchestratorStrategy::Reliable => "reliable",
        }
    }
    pub fn from_str(s: &str) -> Option<OrchestratorStrategy> {
        match s {
            "balanced" => Some(OrchestratorStrategy::Balanced),
            "fastest" => Some(OrchestratorStrategy::Fastest),
            "reliable" => Some(OrchestratorStrategy::Reliable),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WaiterTaskKind {
    Planning,
    Coding,
    Extreme,
}

impl WaiterTaskKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            WaiterTaskKind::Planning => "planning",
            WaiterTaskKind::Coding => "coding",
            WaiterTaskKind::Extreme => "extreme",
        }
    }
    pub fn from_str(s: &str) -> Option<WaiterTaskKind> {
        match s {
            "planning" => Some(WaiterTaskKind::Planning),
            "coding" => Some(WaiterTaskKind::Coding),
            "extreme" => Some(WaiterTaskKind::Extreme),
            _ => None,
        }
    }
    pub fn all() -> [WaiterTaskKind; 3] {
        [WaiterTaskKind::Planning, WaiterTaskKind::Coding, WaiterTaskKind::Extreme]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WaiterRouting {
    pub planning: Vec<ModelId>,
    pub coding: Vec<ModelId>,
    pub extreme: Vec<ModelId>,
}

impl WaiterRouting {
    pub fn tier(&self, task: WaiterTaskKind) -> &Vec<ModelId> {
        match task {
            WaiterTaskKind::Planning => &self.planning,
            WaiterTaskKind::Coding => &self.coding,
            WaiterTaskKind::Extreme => &self.extreme,
        }
    }
    pub fn tier_mut(&mut self, task: WaiterTaskKind) -> &mut Vec<ModelId> {
        match task {
            WaiterTaskKind::Planning => &mut self.planning,
            WaiterTaskKind::Coding => &mut self.coding,
            WaiterTaskKind::Extreme => &mut self.extreme,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestratorConfig {
    pub models: Vec<ModelId>,
    pub response_timeout_ms: i64,
    pub stall_timeout_ms: i64,
    pub max_failovers: i64,
    pub bench_stale_ms: i64,
    pub explore_every: i64,
    pub strategy: OrchestratorStrategy,
    pub circuit_breaker_failures: i64,
    pub circuit_breaker_cooldown_ms: i64,
    pub waiter_enabled: bool,
    pub waiter_routing: WaiterRouting,
    pub extreme_context_chars: i64,
    pub auto_escalate_on_error: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecisionReason {
    Strategy(OrchestratorStrategy),
    Waiter,
    Benchmark,
    Recovery,
    Failover,
    FallbackOpen,
}

impl DecisionReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            DecisionReason::Strategy(s) => s.as_str(),
            DecisionReason::Waiter => "waiter",
            DecisionReason::Benchmark => "benchmark",
            DecisionReason::Recovery => "recovery",
            DecisionReason::Failover => "failover",
            DecisionReason::FallbackOpen => "fallback_open",
        }
    }
}

impl Serialize for DecisionReason {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OrchestratorCandidate {
    pub model: ModelId,
    pub reason: DecisionReason,
    pub score: f64,
    pub circuit: &'static str,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OrchestratorPlan {
    pub primary: ModelId,
    pub reason: DecisionReason,
    pub candidates: Vec<OrchestratorCandidate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<WaiterTaskKind>,
    #[serde(rename = "taskReason", skip_serializing_if = "Option::is_none")]
    pub task_reason: Option<String>,
    #[serde(rename = "hasImages", skip_serializing_if = "Option::is_none")]
    pub has_images: Option<bool>,
}

#[derive(Debug, Clone, Default)]
pub struct PlanContext {
    pub task: Option<WaiterTaskKind>,
    pub reason: Option<String>,
    pub has_images: Option<bool>,
    pub body: Option<serde_json::Value>,
    pub headers: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelSnapshot {
    pub model: ModelId,
    pub enabled: bool,
    pub available: bool,
    pub has_slot: bool,
    pub leader: bool,
    pub circuit: &'static str,
    pub cooldown_remaining_ms: i64,
    pub score: f64,
    pub reliability_score: i64,
    pub speed_score: i64,
    pub success_rate: Option<f64>,
    pub samples: i64,
    pub successes: i64,
    pub failures: i64,
    pub timeouts: i64,
    pub consecutive_failures: i64,
    pub ttft_ewma_ms: Option<i64>,
    pub ttft_p50_ms: Option<i64>,
    pub ttft_p95_ms: Option<i64>,
    pub duration_ewma_ms: Option<i64>,
    pub tokens_per_sec_ewma: Option<f64>,
    pub last_measured_at: Option<String>,
    pub needs_bench: bool,
    pub bench_reason: Option<&'static str>,
    pub failure_breakdown: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OrchestratorRecentEntry {
    pub id: i64,
    pub at: String,
    pub model: String,
    pub account: Option<String>,
    pub transport: Option<String>,
    pub source: String,
    pub decision_reason: Option<String>,
    pub task_kind: Option<String>,
    pub ok: bool,
    pub timed_out: bool,
    pub failure_kind: Option<String>,
    pub ttft_ms: Option<i64>,
    pub duration_ms: i64,
    pub output_tokens: i64,
    pub tokens_per_sec: Option<f64>,
    pub failover_from: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OrchestratorHistoryPoint {
    pub at: String,
    pub model: String,
    pub ok: bool,
    pub timed_out: bool,
    pub ttft_ms: Option<i64>,
    pub duration_ms: i64,
    pub tokens_per_sec: Option<f64>,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OrchestratorSummary {
    pub leader: Option<ModelId>,
    pub enabled_count: i64,
    pub available_count: i64,
    pub total_requests: i64,
    pub resolved_requests: i64,
    pub failover_saves: i64,
    pub effective_accuracy_pct: Option<f64>,
    pub avg_ttft_ms: Option<i64>,
    pub total_outcomes: i64,
    pub total_timeouts: i64,
    pub total_failures: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OrchestratorSnapshot {
    pub config: OrchestratorConfig,
    pub benchmark_running: bool,
    pub summary: OrchestratorSummary,
    pub models: Vec<ModelSnapshot>,
    pub recent: Vec<OrchestratorRecentEntry>,
    pub history: Vec<OrchestratorHistoryPoint>,
}

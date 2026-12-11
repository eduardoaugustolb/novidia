//! Configuração do orquestrador — port de `defaultOrchestratorConfig`/
//! `validateOrchestratorConfig` de `backend/proxy/orchestrator.ts`.

use super::types::*;
use crate::models::ModelId;
use serde_json::Value;

pub fn default_waiter_routing() -> WaiterRouting {
    // Planejamento e tarefas complexas: kimi; implementações rápidas: inkling.
    // glm é o fallback geral e minimax cobre quando o glm estiver instável.
    WaiterRouting {
        planning: vec![ModelId::Kimi, ModelId::Glm, ModelId::Minimax],
        coding: vec![ModelId::Inkling, ModelId::Glm, ModelId::Minimax],
        extreme: vec![ModelId::Kimi, ModelId::Glm, ModelId::Minimax],
    }
}

pub fn default_orchestrator_config() -> OrchestratorConfig {
    OrchestratorConfig {
        models: ModelId::all().to_vec(),
        // O Playground costuma segurar o POST na fila da NVIDIA por ~60 s antes
        // do primeiro evento; 120 s deixa margem para admissão e prefill.
        response_timeout_ms: 120_000,
        stall_timeout_ms: 120_000,
        max_failovers: ModelId::all().len() as i64,
        bench_stale_ms: 300_000,
        explore_every: 6,
        strategy: OrchestratorStrategy::Balanced,
        circuit_breaker_failures: 3,
        circuit_breaker_cooldown_ms: 60_000,
        waiter_enabled: true,
        waiter_routing: default_waiter_routing(),
        extreme_context_chars: 48_000,
        auto_escalate_on_error: true,
    }
}

fn js_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(items) => items.iter().map(js_string).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

fn clamp_int(value: &Value, label: &str, min: i64, max: i64) -> Result<i64, String> {
    let valid = match value {
        Value::Number(n) => n
            .as_i64()
            .filter(|v| *v >= min && *v <= max && v.abs() <= 9_007_199_254_740_991),
        _ => None,
    };
    valid.ok_or_else(|| format!("{label} deve ser um inteiro entre {min} e {max}."))
}

fn validate_model_list(value: &Value, label: &str) -> Result<Vec<ModelId>, String> {
    let Some(items) = value.as_array() else {
        return Err(format!("{label} deve ser um array."));
    };
    let mut unique: Vec<ModelId> = Vec::new();
    for item in items {
        let Some(model) = item.as_str().and_then(ModelId::from_id) else {
            return Err(format!("Modelo desconhecido no orquestrador: {}.", js_string(item)));
        };
        if !unique.contains(&model) {
            unique.push(model);
        }
    }
    if unique.is_empty() {
        return Err(format!("{label} deve conter pelo menos um modelo."));
    }
    Ok(unique)
}

pub fn validate_orchestrator_config(
    patch: &Value,
    current: &OrchestratorConfig,
) -> Result<OrchestratorConfig, String> {
    if !patch.is_object() {
        return Err("Configuração do orquestrador inválida.".to_string());
    }
    let input = patch.as_object().unwrap();
    let mut next = current.clone();
    let has = |k: &str| input.contains_key(k);
    let get = |k: &str| input.get(k).cloned().unwrap_or(Value::Null);

    if has("models") {
        next.models = validate_model_list(&get("models"), "A lista de modelos")?;
    }
    if has("responseTimeoutMs") {
        next.response_timeout_ms = clamp_int(&get("responseTimeoutMs"), "Janela de resposta (ms)", 200, 300_000)?;
    }
    if has("stallTimeoutMs") {
        next.stall_timeout_ms = clamp_int(&get("stallTimeoutMs"), "Prazo entre chunks (ms)", 200, 300_000)?;
    }
    if has("maxFailovers") {
        next.max_failovers = clamp_int(&get("maxFailovers"), "Máximo de tentativas por pedido", 1, 10)?;
    }
    if has("benchStaleMs") {
        next.bench_stale_ms = clamp_int(&get("benchStaleMs"), "Validade do benchmark (ms)", 0, 3_600_000)?;
    }
    if has("exploreEvery") {
        next.explore_every = clamp_int(&get("exploreEvery"), "Intervalo de sonda", 0, 100)?;
    }
    if has("strategy") {
        let v = get("strategy");
        match v.as_str().and_then(OrchestratorStrategy::from_str) {
            Some(s) => next.strategy = s,
            None => return Err("Estratégia inválida. Escolha balanced, fastest ou reliable.".to_string()),
        }
    }
    if has("circuitBreakerFailures") {
        next.circuit_breaker_failures = clamp_int(&get("circuitBreakerFailures"), "Falhas para abrir circuito", 1, 20)?;
    }
    if has("circuitBreakerCooldownMs") {
        next.circuit_breaker_cooldown_ms = clamp_int(&get("circuitBreakerCooldownMs"), "Cooldown do circuito (ms)", 500, 600_000)?;
    }
    if has("waiterEnabled") {
        match get("waiterEnabled") {
            Value::Bool(b) => next.waiter_enabled = b,
            _ => return Err("waiterEnabled deve ser um booleano.".to_string()),
        }
    }
    if has("autoEscalateOnError") {
        match get("autoEscalateOnError") {
            Value::Bool(b) => next.auto_escalate_on_error = b,
            _ => return Err("autoEscalateOnError deve ser um booleano.".to_string()),
        }
    }
    if has("extremeContextChars") {
        next.extreme_context_chars = clamp_int(&get("extremeContextChars"), "Limite de contexto extremo (chars)", 1_000, 2_000_000)?;
    }
    if has("waiterRouting") {
        let routing = get("waiterRouting");
        let Some(obj) = routing.as_object() else {
            return Err("waiterRouting deve ser um objeto com tiers planning, coding e extreme.".to_string());
        };
        for tier in WaiterTaskKind::all() {
            if let Some(v) = obj.get(tier.as_str()) {
                let list = validate_model_list(v, &format!("waiterRouting.{}", tier.as_str()))?;
                *next.waiter_routing.tier_mut(tier) = list;
            }
        }
    }
    Ok(next)
}

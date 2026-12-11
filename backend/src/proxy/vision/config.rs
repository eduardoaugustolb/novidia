//! Configuração de visão — port de `defaultVisionConfig`/
//! `validateVisionConfig` de `backend/proxy/vision.ts`.

use super::types::*;
use crate::models::{adapter, VisionModelId};
use serde_json::Value;

pub const SAMPLE_BENCHMARK_IMAGE_DATA_URL: &str =
    "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

pub fn default_vision_config() -> VisionConfig {
    VisionConfig {
        enabled: true,
        strategy: VisionRoutingStrategy::Fastest,
        models: VisionModelId::all().iter().map(|m| VisionModelIdSerde(*m)).collect(),
        model_overrides: ModelOverrides::default(),
        timeout_ms: 25_000,
        cache_enabled: true,
        cache_ttl_ms: 600_000,
        max_concurrent_images: 4,
        explore_every: 8,
        circuit_breaker_failures: 3,
        circuit_breaker_cooldown_ms: 30_000,
        paligemma_max_tokens: 512,
        paligemma_temperature: 0.4,
        nemotron_max_tokens: 1024,
        nemotron_reasoning_budget: 0,
        nemotron_temperature: 0.3,
        vision_prompt: "Descreva a imagem de forma objetiva e detalhada: transcreva textos visíveis, códigos, mensagens de erro, números, interface e elementos principais.".to_string(),
        keep_original_image_with_description: false,
    }
}

fn js_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        _ => "[object Object]".to_string(),
    }
}

fn clamp_int(value: &Value, label: &str, min: i64, max: i64) -> Result<i64, String> {
    let valid = match value {
        Value::Number(n) => n.as_i64().filter(|v| *v >= min && *v <= max && js_is_safe_int(*v)),
        _ => None,
    };
    valid.ok_or_else(|| format!("{label} deve ser um inteiro entre {min} e {max}."))
}

fn js_is_safe_int(v: i64) -> bool {
    // Number.isSafeInteger
    v.abs() <= 9_007_199_254_740_991
}

fn clamp_float(value: &Value, label: &str, min: f64, max: f64) -> Result<f64, String> {
    let valid = match value {
        Value::Number(n) => n.as_f64().filter(|v| v.is_finite() && *v >= min && *v <= max),
        _ => None,
    };
    valid
        .map(|v| round2(v))
        .ok_or_else(|| format!("{label} deve ser um número entre {min} e {max}."))
}

fn round2(v: f64) -> f64 {
    // Number(value.toFixed(2)) — faixa validada é [0, 2].
    ((v * 100.0) + 0.5).floor() / 100.0
}

pub fn validate_vision_config(patch: &Value, current: &VisionConfig) -> Result<VisionConfig, String> {
    if !patch.is_object() {
        return Err("Configuração de visão inválida.".to_string());
    }
    let input = patch.as_object().unwrap();
    let mut next = current.clone();
    let has = |k: &str| input.contains_key(k);
    let get = |k: &str| input.get(k).cloned().unwrap_or(Value::Null);

    if has("enabled") {
        match get("enabled") {
            Value::Bool(b) => next.enabled = b,
            _ => return Err("enabled deve ser um booleano.".to_string()),
        }
    }
    if has("strategy") {
        let v = get("strategy");
        let parsed = v.as_str().and_then(VisionRoutingStrategy::from_str);
        match parsed {
            Some(s) => next.strategy = s,
            None => return Err("Estratégia inválida. Escolha fastest, balanced ou round_robin.".to_string()),
        }
    }
    if has("models") {
        let arr = get("models");
        let Some(items) = arr.as_array() else {
            return Err("A lista de modelos de visão deve ser um array.".to_string());
        };
        let mut unique: Vec<VisionModelIdSerde> = Vec::new();
        for item in items {
            let id = item.as_str().and_then(VisionModelId::from_id);
            let Some(id) = id else {
                return Err(format!("Modelo de visão desconhecido: {}.", js_string(item)));
            };
            let wrapped = VisionModelIdSerde(id);
            if !unique.contains(&wrapped) {
                unique.push(wrapped);
            }
        }
        if unique.is_empty() {
            return Err("Selecione pelo menos um modelo de visão ativo.".to_string());
        }
        next.models = unique;
    }
    if has("modelOverrides") {
        let overrides = get("modelOverrides");
        let Some(obj) = overrides.as_object() else {
            return Err("modelOverrides deve ser um objeto.".to_string());
        };
        let mut sanitized = next.model_overrides.clone();
        for (model_id, policy) in obj {
            if adapter(model_id).is_none() {
                return Err(format!("Modelo de destino desconhecido: {model_id}."));
            }
            let Some(parsed) = policy.as_str().and_then(VisionModelPolicy::from_str) else {
                return Err(format!("Política de visão inválida para {model_id}: {}.", js_string(policy)));
            };
            if parsed == VisionModelPolicy::Auto {
                sanitized.remove(model_id);
            } else {
                sanitized.insert(model_id, parsed);
            }
        }
        next.model_overrides = sanitized;
    }
    if has("timeoutMs") {
        next.timeout_ms = clamp_int(&get("timeoutMs"), "Timeout da visão (ms)", 500, 300_000)?;
    }
    if has("cacheEnabled") {
        match get("cacheEnabled") {
            Value::Bool(b) => next.cache_enabled = b,
            _ => return Err("cacheEnabled deve ser um booleano.".to_string()),
        }
    }
    if has("cacheTtlMs") {
        next.cache_ttl_ms = clamp_int(&get("cacheTtlMs"), "TTL do cache (ms)", 0, 3_600_000)?;
    }
    if has("maxConcurrentImages") {
        next.max_concurrent_images = clamp_int(&get("maxConcurrentImages"), "Máximo de imagens em paralelo", 1, 16)?;
    }
    if has("exploreEvery") {
        next.explore_every = clamp_int(&get("exploreEvery"), "Intervalo de sonda", 0, 100)?;
    }
    if has("circuitBreakerFailures") {
        next.circuit_breaker_failures = clamp_int(&get("circuitBreakerFailures"), "Falhas para abrir circuito", 1, 20)?;
    }
    if has("circuitBreakerCooldownMs") {
        next.circuit_breaker_cooldown_ms = clamp_int(&get("circuitBreakerCooldownMs"), "Cooldown do circuito (ms)", 500, 600_000)?;
    }
    if has("paligemmaMaxTokens") {
        next.paligemma_max_tokens = clamp_int(&get("paligemmaMaxTokens"), "PaliGemma max_tokens", 32, 4096)?;
    }
    if has("paligemmaTemperature") {
        next.paligemma_temperature = clamp_float(&get("paligemmaTemperature"), "PaliGemma temperature", 0.0, 2.0)?;
    }
    if has("nemotronMaxTokens") {
        next.nemotron_max_tokens = clamp_int(&get("nemotronMaxTokens"), "Nemotron max_tokens", 32, 65_536)?;
    }
    if has("nemotronReasoningBudget") {
        next.nemotron_reasoning_budget = clamp_int(&get("nemotronReasoningBudget"), "Nemotron reasoning_budget", 0, 32_768)?;
    }
    if has("nemotronTemperature") {
        next.nemotron_temperature = clamp_float(&get("nemotronTemperature"), "Nemotron temperature", 0.0, 2.0)?;
    }
    if has("visionPrompt") {
        let v = get("visionPrompt");
        let Some(text) = v.as_str() else {
            return Err("Prompt de visão deve ter entre 1 e 2000 caracteres.".to_string());
        };
        if text.trim().is_empty() || text.encode_utf16().count() > 2000 {
            return Err("Prompt de visão deve ter entre 1 e 2000 caracteres.".to_string());
        }
        next.vision_prompt = text.trim().to_string();
    }
    if has("keepOriginalImageWithDescription") {
        match get("keepOriginalImageWithDescription") {
            Value::Bool(b) => next.keep_original_image_with_description = b,
            _ => return Err("keepOriginalImageWithDescription deve ser um booleano.".to_string()),
        }
    }
    Ok(next)
}

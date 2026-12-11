//! Campos de configuração do proxy — port da montagem de `fields`/
//! `validSetting`/`saveSettings` de `backend/http.ts`.

use crate::dashboard_state::DashboardState;
use crate::http::types::HttpResponse;
use crate::proxy::config::{
    integer, LiveSetting, TransportMode, TransportOrder, GLM_DEFAULT_MIN_OUTPUT_TOKENS,
};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq)]
pub enum SettingFieldKind {
    Choices(Vec<(String, String)>),
    Numeric { min: i64, max: i64 },
    Bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettingField {
    pub id: String,
    pub label: String,
    pub value: Value,
    pub kind: SettingFieldKind,
}

impl SettingField {
    pub fn to_json(&self, current: &Value) -> Value {
        let mut map = Map::new();
        map.insert("id".to_string(), json!(self.id));
        map.insert("label".to_string(), json!(self.label));
        map.insert("value".to_string(), current.clone());
        match &self.kind {
            SettingFieldKind::Choices(choices) => {
                let mut choice_map = Map::new();
                for (k, v) in choices {
                    choice_map.insert(k.clone(), json!(v));
                }
                map.insert("choices".to_string(), Value::Object(choice_map));
            }
            SettingFieldKind::Numeric { min, max } => {
                map.insert("min".to_string(), json!(min));
                map.insert("max".to_string(), json!(max));
            }
            SettingFieldKind::Bool => {}
        }
        Value::Object(map)
    }
}

pub struct ProxySettings {
    pub fields: Vec<SettingField>,
    pub values: Mutex<Map<String, Value>>,
    pub saved: Mutex<Map<String, Value>>,
}

const MAX_TIMER: i64 = 2_147_483_647;

fn numeric(id: &str, label: &str, value: i64, min: i64, max: i64) -> SettingField {
    SettingField {
        id: id.to_string(),
        label: label.to_string(),
        value: json!(value),
        kind: SettingFieldKind::Numeric { min, max },
    }
}

fn transport_mode_choices() -> Vec<(String, String)> {
    vec![
        ("both".to_string(), "Chaves da API e perfis do Playground".to_string()),
        ("api".to_string(), "Somente chaves da API".to_string()),
        ("playground".to_string(), "Somente perfis do Playground".to_string()),
    ]
}

fn transport_order_choices() -> Vec<(String, String)> {
    vec![
        ("api".to_string(), "API NVIDIA primeiro".to_string()),
        ("playground".to_string(), "Playground primeiro".to_string()),
        ("balanced".to_string(), "Mesma prioridade".to_string()),
    ]
}

pub fn env_flag_true(raw: Option<&str>) -> bool {
    let value = raw.unwrap_or("").trim();
    // /^(1|on|true|yes|sim)$/i
    ["1", "on", "true", "yes", "sim"].iter().any(|v| value.eq_ignore_ascii_case(v))
}

pub fn env_flag_disabled(raw: Option<&str>) -> bool {
    // !/^(0|off|false|nao|não)$/i.test(...) invertido pelo chamador
    let value = raw.unwrap_or("").trim().to_lowercase();
    ["0", "off", "false", "nao", "não"].contains(&value.as_str())
}

impl ProxySettings {
    pub fn new(
        initial_limits: (i64, Option<i64>, i64, Option<i64>, i64, i64),
        glm_min_output_tokens: Option<i64>,
        state: Option<&DashboardState>,
        device_mask: Option<bool>,
        env: &HashMap<String, String>,
    ) -> Self {
        let mut fields: Vec<SettingField> = vec![
            SettingField {
                id: "transportMode".to_string(),
                label: "Origens para novas requisições".to_string(),
                value: json!("both"),
                kind: SettingFieldKind::Choices(transport_mode_choices()),
            },
            SettingField {
                id: "priority".to_string(),
                label: "Prioridade de transporte".to_string(),
                value: json!(crate::proxy::config::default_transport_order().as_str()),
                kind: SettingFieldKind::Choices(transport_order_choices()),
            },
            numeric("concurrency", "Concorrência global (0 = automática)", initial_limits.1.unwrap_or(0), 0, MAX_TIMER),
            numeric("perAccount", "Concorrência por conexão (0 = automática)", initial_limits.3.unwrap_or(0), 0, MAX_TIMER),
            numeric("perModel", "Concorrência por modelo", initial_limits.2, 1, MAX_TIMER),
            numeric("queue", "Capacidade da fila", initial_limits.4, 1, MAX_TIMER),
            numeric("queueTimeout", "Prazo na fila (ms)", initial_limits.5, 1, MAX_TIMER),
            numeric(
                "glmMinOutputTokens",
                "Mínimo de saída do GLM (tokens)",
                glm_min_output_tokens.unwrap_or(GLM_DEFAULT_MIN_OUTPUT_TOKENS),
                1,
                MAX_TIMER,
            ),
            SettingField {
                id: "PLAYGROUND_GLM_STREAM_REASONING".to_string(),
                label: "Mostrar raciocínio do GLM".to_string(),
                value: json!(env_flag_true(env.get("PLAYGROUND_GLM_STREAM_REASONING").map(|s| s.as_str()))),
                kind: SettingFieldKind::Bool,
            },
            SettingField {
                id: "rotateDeviceMask".to_string(),
                label: "Trocar a máscara após stall local no Playground".to_string(),
                value: json!(!env_flag_disabled(env.get("PLAYGROUND_DEVICE_MASK_ROTATE").map(|s| s.as_str()))),
                kind: SettingFieldKind::Bool,
            },
        ];
        for setting in LiveSetting::all() {
            let fallback = setting.default_value();
            let raw = env.get(setting.id()).map(|s| s.trim().to_string());
            let parsed: f64 = match &raw {
                Some(v) if !v.is_empty() => v.parse().unwrap_or(f64::NAN),
                _ => fallback as f64,
            };
            let value = if parsed.is_finite() && (parsed as i64) >= setting.min_value() {
                (parsed as i64).min(setting.max_value().unwrap_or(MAX_TIMER))
            } else {
                fallback
            };
            let label = if setting == LiveSetting::WarmPool {
                format!("{} (-1 = automático)", setting.label())
            } else {
                setting.label().to_string()
            };
            fields.push(numeric(
                setting.id(),
                &label,
                value,
                setting.min_value(),
                setting.max_value().unwrap_or(MAX_TIMER),
            ));
        }
        if let Some(mask) = device_mask {
            fields.push(SettingField {
                id: "deviceMask".to_string(),
                label: "Máscara de dispositivo do Chromium".to_string(),
                value: json!(mask),
                kind: SettingFieldKind::Bool,
            });
        }

        let saved_raw: Map<String, Value> = state.map(|s| s.settings()).unwrap_or_default();
        let field_map: HashMap<String, SettingField> = fields.iter().map(|f| (f.id.clone(), f.clone())).collect();
        let saved: Map<String, Value> = saved_raw
            .into_iter()
            .filter(|(id, value)| field_map.get(id).map(|f| valid_value(f, value)).unwrap_or(false))
            .collect();
        let mut values = Map::new();
        for field in &fields {
            values.insert(field.id.clone(), field.value.clone());
        }
        for (k, v) in &saved {
            values.insert(k.clone(), v.clone());
        }
        ProxySettings {
            fields,
            values: Mutex::new(values),
            saved: Mutex::new(saved),
        }
    }

    pub fn valid_value(field: &SettingField, value: &Value) -> bool {
        valid_value(field, value)
    }

    pub fn is_valid(&self, id: &str, value: &Value) -> bool {
        match self.fields.iter().find(|f| f.id == id) {
            Some(field) => valid_value(field, value),
            None => false,
        }
    }

    pub fn get(&self, id: &str) -> Value {
        self.values.lock().unwrap().get(id).cloned().unwrap_or(Value::Null)
    }

    pub fn get_bool(&self, id: &str) -> bool {
        self.get(id) == Value::Bool(true)
    }

    pub fn get_i64(&self, id: &str) -> i64 {
        match self.get(id) {
            Value::Number(n) => n.as_i64().unwrap_or(0),
            _ => 0,
        }
    }

    pub fn get_string(&self, id: &str) -> String {
        match self.get(id) {
            Value::String(s) => s,
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            _ => String::new(),
        }
    }

    pub fn transport_mode(&self) -> TransportMode {
        TransportMode::from_id(&self.get_string("transportMode")).unwrap_or(TransportMode::Both)
    }

    pub fn transport_order(&self) -> TransportOrder {
        TransportOrder::from_id(&self.get_string("priority")).unwrap_or_else(crate::proxy::config::default_transport_order)
    }

    /// Leitor de settings para o gate/transporte: salvo tem precedência
    /// sobre o ambiente (equivalente a `readSetting` no TS).
    pub fn read_setting(&self, id: LiveSetting, env: &HashMap<String, String>) -> Option<String> {
        let saved = self.saved.lock().unwrap();
        if let Some(value) = saved.get(id.id()) {
            return Some(js_to_string(value));
        }
        env.get(id.id()).cloned()
    }

    pub fn apply(&self, changes: &Map<String, Value>) {
        let mut values = self.values.lock().unwrap();
        for (k, v) in changes {
            values.insert(k.clone(), v.clone());
        }
    }

    pub fn settings_list(&self) -> Vec<Value> {
        let values = self.values.lock().unwrap();
        self.fields
            .iter()
            .map(|f| f.to_json(&values.get(&f.id).cloned().unwrap_or(Value::Null)))
            .collect()
    }

    pub fn save(
        &self,
        input: &Value,
        state: Option<&DashboardState>,
        apply: &dyn Fn(&Map<String, Value>),
        notify: &dyn Fn(),
    ) -> HttpResponse {
        let Some(obj) = input.as_object() else {
            return err_response(400, "Configuração inválida.");
        };
        if obj.is_empty() || obj.iter().any(|(id, value)| !self.is_valid(id, value)) {
            return err_response(400, "Confira os limites e os valores das configurações.");
        }
        let mut merged_saved = self.saved.lock().unwrap().clone();
        for (k, v) in obj {
            merged_saved.insert(k.clone(), v.clone());
        }
        if let Some(state) = state {
            state.save_settings(&merged_saved);
        }
        *self.saved.lock().unwrap() = merged_saved;
        apply(obj);
        let reconnect = obj.contains_key("deviceMask");
        notify();
        HttpResponse::json_value(
            200,
            &json!({"settings": self.settings_list(), "reconnect": reconnect}),
        )
        .no_store()
    }
}

fn valid_value(field: &SettingField, value: &Value) -> bool {
    match &field.kind {
        SettingFieldKind::Choices(choices) => {
            value.as_str().map(|s| choices.iter().any(|(k, _)| k == s)).unwrap_or(false)
        }
        SettingFieldKind::Numeric { min, max } => match value {
            Value::Number(n) => n
                .as_i64()
                .map(|v| v >= *min && v <= *max && v.abs() <= 9_007_199_254_740_991)
                .unwrap_or(false),
            _ => false,
        },
        SettingFieldKind::Bool => value.is_boolean(),
    }
}

fn js_to_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else {
                format!("{}", n.as_f64().unwrap_or(0.0))
            }
        }
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

pub fn env_integer(env: &HashMap<String, String>, key: &str, fallback: i64) -> i64 {
    integer(env.get(key).map(|s| s.as_str()), fallback)
}

pub fn _unused(_: Map<String, Value>) {}

fn err_response(status: i64, message: &str) -> HttpResponse {
    let (code, body) = crate::proxy::protocol::error_response_body(false, status, message);
    HttpResponse::json_value(code, &body)
}

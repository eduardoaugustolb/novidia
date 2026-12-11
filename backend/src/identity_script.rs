//! Script de máscara de dispositivo injetado antes de qualquer navegação —
//! port de `deviceScript` em `backend/identity.ts`.
//!
//! O template JS é byte-idêntico ao produzido pelo TS (extraído da saída
//! real e guardado em `identity_assets/device-script-template.js`); apenas o
//! objeto `data` é serializado aqui, com a mesma ordem de chaves.

use crate::identity::{client_hint_platform, navigator_platform, DeviceIdentity};
use serde_json::{json, Map, Value};

const TEMPLATE: &str = include_str!("identity_assets/device-script-template.js");

/// `JSON.stringify` do JS imprime `1`, não `1.0`, para floats integrais.
fn js_number(f: f64) -> Value {
    if f == f.trunc() && f.abs() < 9_007_199_254_740_992.0 {
        json!(f as i64)
    } else {
        json!(f)
    }
}

fn brands(identity: &DeviceIdentity) -> Vec<Value> {
    match identity.build.as_ref().and_then(|b| b.split('.').next()) {
        Some(major) => vec![
            json!({"brand": "Chromium", "version": major}),
            json!({"brand": "Not_A Brand", "version": "24"}),
        ],
        None => Vec::new(),
    }
}

pub fn device_script_for(identity: &DeviceIdentity, native_viewport: bool) -> String {
    let major_present = identity.build.as_ref().and_then(|b| b.split('.').next()).is_some();
    let mut data = Map::new();
    data.insert("nativeViewport".to_string(), Value::Bool(native_viewport));
    data.insert(
        "userAgent".to_string(),
        identity.user_agent.clone().map(Value::String).unwrap_or(Value::Null),
    );
    data.insert("platform".to_string(), Value::String(navigator_platform(identity.os).to_string()));
    data.insert(
        "language".to_string(),
        identity.languages.first().cloned().map(Value::String).unwrap_or(Value::Null),
    );
    data.insert(
        "languages".to_string(),
        Value::Array(identity.languages.iter().map(|l| Value::String(l.clone())).collect()),
    );
    data.insert("timezone".to_string(), Value::String(identity.timezone.clone()));
    data.insert("hardwareConcurrency".to_string(), json!(identity.hardware_concurrency));
    data.insert("deviceMemory".to_string(), json!(identity.device_memory));
    data.insert("deviceScaleFactor".to_string(), js_number(identity.device_scale_factor));
    data.insert("screen".to_string(), json!({"width": identity.screen.width, "height": identity.screen.height}));
    data.insert(
        "viewport".to_string(),
        json!({"width": identity.viewport.width, "height": identity.viewport.height}),
    );
    data.insert("webglVendor".to_string(), Value::String(identity.webgl_vendor.to_string()));
    data.insert("webglRenderer".to_string(), Value::String(identity.webgl_renderer.to_string()));
    let client_hints: Value = if major_present {
        let brand_list = brands(identity);
        let full_version_list: Vec<Value> = brand_list
            .iter()
            .map(|b| {
                json!({
                    "brand": b.get("brand").cloned().unwrap_or(Value::Null),
                    "version": identity.build.clone().map(Value::String).unwrap_or(Value::Null)
                })
            })
            .collect();
        let platform_version = match identity.os.as_str() {
            "macos" => "14.5.0",
            "windows" => "15.0.0",
            _ => "6.5.0",
        };
        json!({
            "brands": brand_list,
            "fullVersionList": full_version_list,
            "platform": client_hint_platform(identity.os),
            "platformVersion": platform_version,
            "architecture": "x86",
            "bitness": "64",
            "uaFullVersion": identity.build.clone().map(Value::String).unwrap_or(Value::Null)
        })
    } else {
        Value::Null
    };
    data.insert("clientHints".to_string(), client_hints);
    let data_json = serde_json::to_string(&Value::Object(data)).unwrap_or_default();
    // O template em disco termina com \n; o template literal do TS não.
    TEMPLATE.replace("__DATA_JSON__", &data_json).trim_end_matches('\n').to_string()
}

/// Script para a conta, com a identidade e o ambiente atuais do processo.
pub fn device_script(name: &str, native_viewport: bool) -> String {
    let identity = crate::identity::identity_for(name);
    device_script_for(&identity, native_viewport)
}

//! Settings do host.
//!
//! As settings são mantidas em um documento JSON genérico em
//! `<home>/settings.json`. O host valida cada alteração contra o esquema
//! declarado em [`novidia_config::settings`] (modelo, provider, temperatura,
//! tools, MCP servers, sandbox, telemetria) antes de gravá-la, e responde
//! sempre com o estado resolvido (defaults sobrepostos às alterações).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Map, Value};

use crate::error::HostError;

/// Nome do documento de settings dentro do home do host.
pub const SETTINGS_FILE_NAME: &str = "settings.json";

/// Documento de settings do host.
#[derive(Debug)]
pub struct SettingsStore {
    path: PathBuf,
    state: Mutex<Value>,
}

impl SettingsStore {
    /// Cria o store apontando para `<home>/settings.json`.
    pub fn new(home: impl AsRef<Path>) -> Self {
        Self {
            path: home.as_ref().join(SETTINGS_FILE_NAME),
            state: Mutex::new(Value::Object(Map::new())),
        }
    }

    /// Caminho do documento de settings.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Carrega as alterações persistidas do disco.
    pub async fn load(&self) -> Result<Value, HostError> {
        let text = match tokio::fs::read_to_string(&self.path).await {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let mut state = self.lock();
                *state = Value::Object(Map::new());
                return Ok(Value::Object(Map::new()));
            }
            Err(error) => return Err(HostError::Internal(error.to_string())),
        };
        if text.trim().is_empty() {
            let mut state = self.lock();
            *state = Value::Object(Map::new());
            return Ok(Value::Object(Map::new()));
        }
        let value: Value = serde_json::from_str(&text).map_err(|error| {
            HostError::Internal(format!(
                "settings inválidos em `{}`: {error}",
                self.path.display()
            ))
        })?;
        let object = value.as_object().ok_or_else(|| {
            HostError::Internal(format!(
                "settings inválidos em `{}`: o documento deve ser um objeto",
                self.path.display()
            ))
        })?;
        let object = object.clone();
        let mut state = self.lock();
        *state = Value::Object(object.clone());
        Ok(Value::Object(object))
    }

    /// Estado resolvido: defaults sobrepostos às alterações persistidas.
    pub async fn state(&self) -> Result<Value, HostError> {
        let overrides = self.load().await?;
        Ok(resolve(&overrides))
    }

    /// Aplica alterações válidas e devolve o estado atualizado.
    pub async fn apply(&self, changes: &Value) -> Result<Value, HostError> {
        let changes = changes
            .as_object()
            .ok_or_else(|| HostError::Invalid("changes deve ser um objeto JSON".to_string()))?;
        let mut overrides = self.load().await?;
        let overrides = overrides
            .as_object_mut()
            .ok_or_else(|| HostError::Internal("settings internos corrompidos".to_string()))?;
        for (key, value) in changes {
            validate(key, value)?;
            overrides.insert(key.clone(), value.clone());
        }
        let stored = Value::Object(overrides.clone());
        self.persist(&stored).await?;
        Ok(resolve(&stored))
    }

    async fn persist(&self, value: &Value) -> Result<(), HostError> {
        if let Some(parent) = self.path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|error| HostError::Internal(error.to_string()))?;
        }
        let mut text = serde_json::to_string_pretty(value)
            .map_err(|error| HostError::Internal(error.to_string()))?;
        text.push('\n');
        let temporary = self.path.with_extension("json.tmp");
        tokio::fs::write(&temporary, text)
            .await
            .map_err(|error| HostError::Internal(error.to_string()))?;
        tokio::fs::rename(&temporary, &self.path)
            .await
            .map_err(|error| HostError::Internal(error.to_string()))?;
        let mut state = self.lock();
        *state = value.clone();
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Value> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Defaults do host, espelhando `novidia_config::settings::default_settings`.
fn defaults() -> Value {
    serde_json::json!({
        "provider": "deepseek",
        "model": "deepseek-v4-pro",
        "reasoningEffort": null,
        "baseUrl": "https://api.deepseek.com/anthropic",
        "temperature": 0.0,
        "maxTokens": 256000,
        "defaultContextWindow": 1000000,
        "tools": [],
        "mcpServers": [],
        "skills": [],
        "sandbox": "workspace-write",
        "telemetry": false,
        "rtkEnabled": true
    })
}

/// Sobrepõe as alterações aos defaults do host.
fn resolve(overrides: &Value) -> Value {
    let mut resolved = defaults();
    let (Some(resolved_object), Some(overrides_object)) =
        (resolved.as_object_mut(), overrides.as_object())
    else {
        return resolved;
    };
    for (key, value) in overrides_object {
        resolved_object.insert(key.clone(), value.clone());
    }
    resolved
}

/// Valida uma alteração contra o esquema de settings do host.
fn validate(key: &str, value: &Value) -> Result<(), HostError> {
    let invalid = |message: &str| HostError::Invalid(format!("setting `{key}`: {message}"));
    match key {
        "provider" => {
            let text = value.as_str().ok_or_else(|| invalid("deve ser texto"))?;
            if text.trim().is_empty() {
                return Err(invalid("não pode ser vazio"));
            }
        }
        "model" => {
            let text = value.as_str().ok_or_else(|| invalid("deve ser texto"))?;
            if text.trim().is_empty() {
                return Err(invalid("não pode ser vazio"));
            }
        }
        "reasoningEffort" => {
            if value.is_null() {
                return Ok(());
            }
            let text = value.as_str().ok_or_else(|| invalid("deve ser texto"))?;
            if !matches!(text, "off" | "low" | "high" | "max") {
                return Err(invalid("deve ser off, low, high ou max"));
            }
        }
        "baseUrl" => {
            if value.is_null() {
                return Ok(());
            }
            let text = value.as_str().ok_or_else(|| invalid("deve ser texto"))?;
            let rest = text
                .strip_prefix("https://")
                .or_else(|| text.strip_prefix("http://"))
                .ok_or_else(|| invalid("a URL deve começar com http:// ou https://"))?;
            if rest.is_empty() {
                return Err(invalid("a URL deve nomear um host"));
            }
            if text.contains('?') || text.contains('#') {
                return Err(invalid("a URL não pode ter query nem fragmento"));
            }
            let authority = rest.split('/').next().unwrap_or_default();
            if authority.contains('@') {
                return Err(invalid("a URL não pode embutir credenciais"));
            }
        }
        "temperature" => {
            let number = value.as_f64().ok_or_else(|| invalid("deve ser número"))?;
            if !(0.0..=2.0).contains(&number) {
                return Err(invalid("deve estar entre 0 e 2"));
            }
        }
        "maxTokens" | "defaultContextWindow" => {
            let number = value.as_i64().ok_or_else(|| invalid("deve ser inteiro"))?;
            if number <= 0 {
                return Err(invalid("deve ser um inteiro positivo"));
            }
        }
        "tools" | "skills" => {
            let list = value
                .as_array()
                .ok_or_else(|| invalid("deve ser uma lista"))?;
            for item in list {
                let text = item
                    .as_str()
                    .ok_or_else(|| invalid("deve conter apenas textos"))?;
                if text.trim().is_empty() {
                    return Err(invalid("não pode conter itens vazios"));
                }
            }
        }
        "mcpServers" => {
            let list = value
                .as_array()
                .ok_or_else(|| invalid("deve ser uma lista"))?;
            for item in list {
                let server = item
                    .as_object()
                    .ok_or_else(|| invalid("deve conter objetos"))?;
                let name = server
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("cada servidor precisa de `name`"))?;
                if name.trim().is_empty() {
                    return Err(invalid("cada servidor precisa de `name` não vazio"));
                }
                let command = server
                    .get("command")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("cada servidor precisa de `command`"))?;
                if command.trim().is_empty() {
                    return Err(invalid("cada servidor precisa de `command` não vazio"));
                }
                if let Some(args) = server.get("args") {
                    let args = args
                        .as_array()
                        .ok_or_else(|| invalid("`args` deve ser uma lista"))?;
                    for argument in args {
                        if !argument.is_string() {
                            return Err(invalid("`args` deve conter apenas textos"));
                        }
                    }
                }
                if let Some(enabled) = server.get("enabled")
                    && !enabled.is_boolean()
                {
                    return Err(invalid("`enabled` deve ser booleano"));
                }
            }
        }
        "sandbox" => {
            let text = value.as_str().ok_or_else(|| invalid("deve ser texto"))?;
            if !matches!(text, "read-only" | "workspace-write" | "danger-full-access") {
                return Err(invalid(
                    "deve ser read-only, workspace-write ou danger-full-access",
                ));
            }
        }
        "approvalMode" => {
            let text = value.as_str().ok_or_else(|| invalid("deve ser texto"))?;
            if !matches!(text, "normal" | "accept_edits" | "yolo") {
                return Err(invalid("deve ser normal, accept_edits ou yolo"));
            }
        }
        "telemetry" | "rtkEnabled" => {
            if !value.is_boolean() {
                return Err(invalid("deve ser booleano"));
            }
        }
        other => {
            return Err(HostError::Invalid(format!(
                "setting desconhecido: `{other}`"
            )));
        }
    }
    Ok(())
}

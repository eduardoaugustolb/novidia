//! Envelopes do protocolo remoto tipado.
//!
//! O protocolo é o mesmo contrato transportado pelo gateway do harness
//! original (`packages/typert/protocol`): toda chamada é um
//! [`RemoteRequest`] identificado por `id`, com `namespace`, `method` e
//! `params` em JSON; toda resposta é um [`RemoteResponse`] que carrega
//! `result` em caso de sucesso ou [`RemoteError`] em caso de falha.
//!
//! O envelope de erro preserva o vocabulário do original: `code` é uma
//! chave estável (`namespace/not-found`, `method/not-found`,
//! `params/invalid`, ...), `message` é legível por humanos e `retryable`
//! diz ao cliente se repetir a mesma chamada pode funcionar depois.
//!
//! A descrição dos parâmetros de cada método é um [`RemoteSchema`], um
//! documento JSON Schema simples validado localmente por
//! [`RemoteSchema::validate`].

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Cabeçalho de credencial preferido pelo host local.
pub const CREDENTIAL_HEADER: &str = "x-novidia-host-token";
/// Cabeçalho de credencial legado ainda aceito pelo host local.
pub const LEGACY_CREDENTIAL_HEADER: &str = "x-dsh-auth-token";

/// Uma chamada remota tipada.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoteRequest {
    /// Identificador da chamada; a resposta o repete.
    pub id: String,
    /// Namespace que dona o serviço chamado.
    pub namespace: String,
    /// Nome do método dentro do namespace.
    pub method: String,
    /// Parâmetros JSON do método.
    #[serde(default)]
    pub params: Value,
}

impl RemoteRequest {
    /// Cria um envelope de chamada.
    pub fn new(
        id: impl Into<String>,
        namespace: impl Into<String>,
        method: impl Into<String>,
        params: Value,
    ) -> Self {
        Self {
            id: id.into(),
            namespace: namespace.into(),
            method: method.into(),
            params,
        }
    }

    /// Endpoint canônico `<namespace>/<method>` da chamada.
    pub fn endpoint(&self) -> String {
        format!("{}/{}", self.namespace, self.method)
    }
}

/// A resposta a uma chamada remota.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoteResponse {
    /// Identificador da chamada respondida.
    pub id: String,
    /// `true` quando `result` carrega a saída do método.
    pub ok: bool,
    /// Saída do método em caso de sucesso.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// Falha do método em caso de erro.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RemoteError>,
}

impl RemoteResponse {
    /// Envelope de sucesso.
    pub fn ok(id: impl Into<String>, result: Value) -> Self {
        Self {
            id: id.into(),
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    /// Envelope de erro.
    pub fn error(id: impl Into<String>, error: RemoteError) -> Self {
        Self {
            id: id.into(),
            ok: false,
            result: None,
            error: Some(error),
        }
    }

    /// Converte o envelope no resultado ou no erro correspondente.
    pub fn into_result(self) -> Result<Value, RemoteError> {
        if self.ok {
            return self.result.ok_or_else(|| {
                RemoteError::new(
                    "protocol/invalid-response",
                    "successful response without a result payload",
                )
            });
        }
        Err(self.error.unwrap_or_else(|| {
            RemoteError::new(
                "protocol/invalid-response",
                "failed response without an error payload",
            )
        }))
    }
}

/// Uma falha remota com código estável.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{code}: {message}")]
pub struct RemoteError {
    /// Código estável da falha, como `namespace/not-found`.
    pub code: String,
    /// Mensagem legível por humanos.
    pub message: String,
    /// Indica que repetir a mesma chamada pode funcionar depois.
    #[serde(default)]
    pub retryable: bool,
}

impl RemoteError {
    /// Cria uma falha não repetível.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: false,
        }
    }

    /// Cria uma falha que o cliente pode repetir.
    pub fn retryable(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: true,
        }
    }
}

/// Um método publicado por um serviço remoto.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoteMethod {
    /// Nome do método dentro do namespace.
    pub name: String,
    /// Descrição legível do método.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Schema dos parâmetros; ausente significa "qualquer JSON é aceito".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<RemoteSchema>,
}

impl RemoteMethod {
    /// Cria um método sem schema de parâmetros.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: None,
            params: None,
        }
    }

    /// Cria um método com schema de parâmetros.
    pub fn with_schema(name: impl Into<String>, schema: RemoteSchema) -> Self {
        Self {
            name: name.into(),
            description: None,
            params: Some(schema),
        }
    }
}

/// O schema JSON dos parâmetros de um método remoto.
///
/// O subconjunto suportado é o suficiente para descrever os parâmetros dos
/// controladores expostos pelo harness: `type`, `enum`, `const`,
/// `properties`, `required`, `additionalProperties`, `items`, `minimum`,
/// `maximum`, `minLength`, `maxLength`, `minItems` e `maxItems`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoteSchema {
    /// Namespace dona do método descrito.
    pub namespace: String,
    /// Método descrito.
    pub method: String,
    /// Documento JSON Schema.
    pub document: Value,
}

impl RemoteSchema {
    /// Cria um schema a partir de um documento JSON Schema.
    pub fn new(namespace: impl Into<String>, method: impl Into<String>, document: Value) -> Self {
        Self {
            namespace: namespace.into(),
            method: method.into(),
            document,
        }
    }

    /// Cria um schema que aceita qualquer valor JSON.
    pub fn any(namespace: impl Into<String>, method: impl Into<String>) -> Self {
        Self::new(namespace, method, Value::Object(Map::new()))
    }

    /// Documento JSON Schema do schema.
    pub fn document(&self) -> &Value {
        &self.document
    }

    /// Valida os parâmetros de uma chamada contra o schema.
    ///
    /// Um documento vazio (ou não-objeto) aceita qualquer valor; todo o resto
    /// é validado contra o subconjunto suportado.
    pub fn validate(&self, params: &Value) -> Result<(), SchemaError> {
        let Some(schema) = self.document.as_object() else {
            return Ok(());
        };
        validate_value(schema, params, "$")
    }
}

/// Uma falha de validação de schema.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SchemaError {
    /// O documento de schema não é utilizável.
    #[error("invalid schema: {0}")]
    InvalidSchema(String),
    /// Os parâmetros não casam com o schema.
    #[error("params do not match schema at {path}: {message}")]
    InvalidParams {
        /// Caminho do valor rejeitado dentro dos parâmetros.
        path: String,
        /// Motivo da rejeição.
        message: String,
    },
}

fn invalid(path: &str, message: impl Into<String>) -> SchemaError {
    SchemaError::InvalidParams {
        path: path.to_string(),
        message: message.into(),
    }
}

fn matches_type(value: &Value, ty: &str) -> bool {
    match ty {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.as_f64().is_some_and(|number| number.fract() == 0.0),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        _ => true,
    }
}

fn type_names(schema: &Map<String, Value>) -> Result<Vec<String>, SchemaError> {
    match schema.get("type") {
        None => Ok(Vec::new()),
        Some(Value::String(name)) => Ok(vec![name.clone()]),
        Some(Value::Array(names)) => names
            .iter()
            .map(|name| {
                name.as_str().map(str::to_string).ok_or_else(|| {
                    SchemaError::InvalidSchema("\"type\" entries must be strings".to_string())
                })
            })
            .collect(),
        Some(_) => Err(SchemaError::InvalidSchema(
            "\"type\" must be a string or an array of strings".to_string(),
        )),
    }
}

fn validate_value(
    schema: &Map<String, Value>,
    value: &Value,
    path: &str,
) -> Result<(), SchemaError> {
    let types = type_names(schema)?;
    if !types.is_empty() && !types.iter().any(|ty| matches_type(value, ty)) {
        return Err(invalid(
            path,
            format!(
                "expected type {}, got {}",
                types.join(" | "),
                type_of(value)
            ),
        ));
    }

    if let Some(expected) = schema.get("const") {
        if value != expected {
            return Err(invalid(path, "value differs from the declared constant"));
        }
    }

    if let Some(Value::Array(options)) = schema.get("enum") {
        if !options.iter().any(|option| option == value) {
            return Err(invalid(path, "value is not one of the enumerated options"));
        }
    }

    if let Some(number) = value.as_f64() {
        if let Some(minimum) = schema.get("minimum").and_then(Value::as_f64) {
            if number < minimum {
                return Err(invalid(
                    path,
                    format!("value is below the minimum {minimum}"),
                ));
            }
        }
        if let Some(maximum) = schema.get("maximum").and_then(Value::as_f64) {
            if number > maximum {
                return Err(invalid(
                    path,
                    format!("value is above the maximum {maximum}"),
                ));
            }
        }
    }

    if let Some(text) = value.as_str() {
        let length = text.chars().count() as u64;
        if let Some(minimum) = schema.get("minLength").and_then(Value::as_u64) {
            if length < minimum {
                return Err(invalid(
                    path,
                    format!("string is shorter than the minimum length {minimum}"),
                ));
            }
        }
        if let Some(maximum) = schema.get("maxLength").and_then(Value::as_u64) {
            if length > maximum {
                return Err(invalid(
                    path,
                    format!("string is longer than the maximum length {maximum}"),
                ));
            }
        }
    }

    if let Some(items) = value.as_array() {
        if let Some(minimum) = schema.get("minItems").and_then(Value::as_u64) {
            if (items.len() as u64) < minimum {
                return Err(invalid(
                    path,
                    format!("array has fewer than {minimum} items"),
                ));
            }
        }
        if let Some(maximum) = schema.get("maxItems").and_then(Value::as_u64) {
            if (items.len() as u64) > maximum {
                return Err(invalid(
                    path,
                    format!("array has more than {maximum} items"),
                ));
            }
        }
        if let Some(item_schema) = schema.get("items").and_then(Value::as_object) {
            for (index, item) in items.iter().enumerate() {
                validate_value(item_schema, item, &format!("{path}[{index}]"))?;
            }
        }
    }

    if let Some(object) = value.as_object() {
        if let Some(Value::Array(required)) = schema.get("required") {
            for name in required.iter().filter_map(Value::as_str) {
                if !object.contains_key(name) {
                    return Err(invalid(path, format!("missing required property `{name}`")));
                }
            }
        }
        let properties = schema.get("properties").and_then(Value::as_object);
        let additional = schema.get("additionalProperties");
        for (name, property) in object {
            let child_path = format!("{path}.{name}");
            match properties.and_then(|properties| properties.get(name)) {
                Some(property_schema) => {
                    let property_schema = property_schema.as_object().ok_or_else(|| {
                        SchemaError::InvalidSchema(format!(
                            "property `{name}` must be described by an object schema"
                        ))
                    })?;
                    validate_value(property_schema, property, &child_path)?;
                }
                None => {
                    if let Some(Value::Bool(false)) = additional {
                        return Err(invalid(
                            &child_path,
                            "property is not declared by the schema",
                        ));
                    }
                    if let Some(extra) = additional.and_then(Value::as_object) {
                        validate_value(extra, property, &child_path)?;
                    }
                }
            }
        }
    }

    Ok(())
}

fn type_of(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Um evento de um stream remoto.
///
/// O stream de um namespace entrega notificações; uma falha de transporte ou
/// de reconexão é entregue como [`RemoteEvent::Error`] para que o consumidor
/// não confunda "stream quebrado" com "stream encerrado".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum RemoteEvent {
    /// Uma notificação do host remoto.
    Notification {
        /// Namespace do stream onde a notificação chegou.
        namespace: String,
        /// Nome do evento.
        event: String,
        /// Carga útil da notificação.
        data: Value,
        /// Identificador do evento, quando o host o fornece.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// Uma falha no stream remoto.
    Error {
        /// Código estável da falha.
        code: String,
        /// Mensagem legível da falha.
        message: String,
        /// Indica que a falha pode se resolver sozinha.
        retryable: bool,
    },
}

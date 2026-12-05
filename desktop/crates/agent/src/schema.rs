//! JSON Schema validation of tool arguments with friendly error messages.

use serde_json::Value;
use thiserror::Error;

/// One schema violation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaViolation {
    /// JSON pointer-ish path of the offending value (`""` for the root).
    pub path: String,
    /// Human-readable explanation.
    pub message: String,
}

impl std::fmt::Display for SchemaViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.path.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{}: {}", self.path, self.message)
        }
    }
}

/// Failure while parsing or validating tool arguments.
#[derive(Debug, Error)]
#[error("invalid arguments for tool \"{tool}\": {reason}")]
pub struct ArgumentError {
    pub tool: String,
    pub reason: String,
    pub violations: Vec<SchemaViolation>,
}

impl ArgumentError {
    pub fn new(tool: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            tool: tool.into(),
            reason: reason.into(),
            violations: Vec::new(),
        }
    }
}

/// Parses and validates the arguments of a tool call.
///
/// `raw` may be a JSON string (as delivered by most providers) or an already
/// decoded JSON value. The returned value is the validated object.
pub fn parse_tool_arguments(tool: &str, raw: &str, schema: &Value) -> Result<Value, ArgumentError> {
    let parsed: Value = serde_json::from_str(raw).map_err(|error| {
        ArgumentError::new(
            tool,
            format!("os argumentos não são um JSON válido ({error})."),
        )
    })?;
    validate_tool_arguments(tool, parsed, schema)
}

/// Validates already decoded arguments against a JSON Schema.
pub fn validate_tool_arguments(
    tool: &str,
    arguments: Value,
    schema: &Value,
) -> Result<Value, ArgumentError> {
    let violations = validate_value(&arguments, schema, "");
    if violations.is_empty() {
        Ok(arguments)
    } else {
        let reason = violations
            .iter()
            .map(|violation| violation.to_string())
            .collect::<Vec<_>>()
            .join("; ");
        Err(ArgumentError {
            tool: tool.to_owned(),
            reason,
            violations,
        })
    }
}

/// Validates a value against the supported JSON Schema subset.
pub fn validate_value(value: &Value, schema: &Value, path: &str) -> Vec<SchemaViolation> {
    let mut violations = Vec::new();
    let Some(schema) = schema.as_object() else {
        return violations;
    };

    if let Some(expected) = schema.get("type")
        && !matches_type(value, expected)
    {
        violations.push(SchemaViolation {
            path: path.to_owned(),
            message: format!(
                "esperava o tipo {}, recebeu {}",
                describe_type(expected),
                describe_value(value)
            ),
        });
        return violations;
    }

    if let Some(Value::Array(allowed)) = schema.get("enum")
        && !allowed.contains(value)
    {
        violations.push(SchemaViolation {
            path: path.to_owned(),
            message: "valor fora das opções permitidas".to_owned(),
        });
    }

    if let Some(expected) = schema.get("const")
        && value != expected
    {
        violations.push(SchemaViolation {
            path: path.to_owned(),
            message: "valor constante diferente do esperado".to_owned(),
        });
    }

    if let Some(minimum) = schema.get("minimum").and_then(Value::as_f64)
        && let Some(number) = value.as_f64()
        && number < minimum
    {
        violations.push(SchemaViolation {
            path: path.to_owned(),
            message: format!("valor mínimo esperado: {minimum}"),
        });
    }

    if let Some(maximum) = schema.get("maximum").and_then(Value::as_f64)
        && let Some(number) = value.as_f64()
        && number > maximum
    {
        violations.push(SchemaViolation {
            path: path.to_owned(),
            message: format!("valor máximo esperado: {maximum}"),
        });
    }

    if let Some(min_length) = schema.get("minLength").and_then(Value::as_u64)
        && let Some(text) = value.as_str()
        && (text.chars().count() as u64) < min_length
    {
        violations.push(SchemaViolation {
            path: path.to_owned(),
            message: format!("texto curto demais (mínimo {min_length} caracteres)"),
        });
    }

    if let Some(max_length) = schema.get("maxLength").and_then(Value::as_u64)
        && let Some(text) = value.as_str()
        && (text.chars().count() as u64) > max_length
    {
        violations.push(SchemaViolation {
            path: path.to_owned(),
            message: format!("texto longo demais (máximo {max_length} caracteres)"),
        });
    }

    if let Some(min_items) = schema.get("minItems").and_then(Value::as_u64)
        && let Some(items) = value.as_array()
        && (items.len() as u64) < min_items
    {
        violations.push(SchemaViolation {
            path: path.to_owned(),
            message: format!("poucos itens (mínimo {min_items})"),
        });
    }

    if let Some(max_items) = schema.get("maxItems").and_then(Value::as_u64)
        && let Some(items) = value.as_array()
        && (items.len() as u64) > max_items
    {
        violations.push(SchemaViolation {
            path: path.to_owned(),
            message: format!("muitos itens (máximo {max_items})"),
        });
    }

    match value {
        Value::Object(object) => {
            if let Some(required) = schema.get("required").and_then(Value::as_array) {
                for key in required.iter().filter_map(Value::as_str) {
                    if !object.contains_key(key) {
                        violations.push(SchemaViolation {
                            path: join_path(path, key),
                            message: "campo obrigatório ausente".to_owned(),
                        });
                    }
                }
            }

            let properties = schema.get("properties").and_then(Value::as_object);
            if let Some(properties) = properties {
                for (key, child) in object {
                    if let Some(child_schema) = properties.get(key) {
                        violations.extend(validate_value(
                            child,
                            child_schema,
                            &join_path(path, key),
                        ));
                    }
                }
            }

            match schema.get("additionalProperties") {
                Some(Value::Bool(false)) => {
                    for key in object.keys() {
                        let known =
                            properties.is_some_and(|properties| properties.contains_key(key));
                        if !known {
                            violations.push(SchemaViolation {
                                path: join_path(path, key),
                                message: "campo não permitido pelo schema".to_owned(),
                            });
                        }
                    }
                }
                Some(child_schema @ Value::Object(_)) => {
                    for (key, child) in object {
                        let known =
                            properties.is_some_and(|properties| properties.contains_key(key));
                        if !known {
                            violations.extend(validate_value(
                                child,
                                child_schema,
                                &join_path(path, key),
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
        Value::Array(items) => {
            if let Some(item_schema) = schema.get("items") {
                for (index, item) in items.iter().enumerate() {
                    violations.extend(validate_value(
                        item,
                        item_schema,
                        &join_path(path, index.to_string().as_str()),
                    ));
                }
            }
        }
        _ => {}
    }

    violations
}

fn join_path(path: &str, segment: &str) -> String {
    if path.is_empty() {
        segment.to_owned()
    } else {
        format!("{path}.{segment}")
    }
}

fn matches_type(value: &Value, expected: &Value) -> bool {
    match expected {
        Value::String(name) => matches_single_type(value, name),
        Value::Array(names) => names
            .iter()
            .filter_map(Value::as_str)
            .any(|name| matches_single_type(value, name)),
        _ => true,
    }
}

fn matches_single_type(value: &Value, name: &str) -> bool {
    match name {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.is_i64() || value.is_u64(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        _ => true,
    }
}

fn describe_type(expected: &Value) -> String {
    match expected {
        Value::String(name) => name.clone(),
        Value::Array(names) => names
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" ou "),
        _ => "desconhecido".to_owned(),
    }
}

fn describe_value(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(_) => "booleano".to_owned(),
        Value::Number(number) => number.to_string(),
        Value::String(_) => "texto".to_owned(),
        Value::Array(_) => "lista".to_owned(),
        Value::Object(_) => "objeto".to_owned(),
    }
}

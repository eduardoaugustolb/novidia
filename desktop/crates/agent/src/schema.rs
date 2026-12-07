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
    let parsed: Value = match serde_json::from_str(raw) {
        Ok(value) => value,
        Err(original_error) => {
            let repaired = repair_json_string(raw);
            serde_json::from_str(&repaired).map_err(|_| {
                ArgumentError::new(
                    tool,
                    format!(
                        "os argumentos não são um JSON válido ({original_error}). {}",
                        compact_schema_hint(schema)
                    ),
                )
            })?
        }
    };
    validate_tool_arguments(tool, parsed, schema)
}

/// Attempts deterministic repair of common small-model JSON formatting glitches:
/// markdown code fences, trailing commas, and unclosed braces/brackets.
pub fn repair_json_string(raw: &str) -> String {
    let mut text = raw.trim();
    if let Some(rest) = text.strip_prefix("```json") {
        text = rest.trim_start();
    } else if let Some(rest) = text.strip_prefix("```") {
        text = rest.trim_start();
    }
    if let Some(rest) = text.strip_suffix("```") {
        text = rest.trim_end();
    }

    let cleaned = strip_trailing_commas(text);
    balance_delimiters(&cleaned)
}

fn strip_trailing_commas(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut in_string = false;
    let mut escaped = false;
    let mut index = 0;

    while index < chars.len() {
        let ch = chars[index];
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            index += 1;
            continue;
        }

        if ch == '"' {
            in_string = true;
            out.push(ch);
            index += 1;
            continue;
        }

        if ch == ',' {
            let mut lookahead = index + 1;
            while lookahead < chars.len() && chars[lookahead].is_whitespace() {
                lookahead += 1;
            }
            if lookahead < chars.len() && matches!(chars[lookahead], '}' | ']') {
                index += 1;
                continue;
            }
        }

        out.push(ch);
        index += 1;
    }

    out
}

fn balance_delimiters(input: &str) -> String {
    let mut stack: Vec<char> = Vec::new();
    let mut in_string = false;
    let mut escaped = false;

    for ch in input.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => stack.push('}'),
            '[' => stack.push(']'),
            '}' | ']' => {
                if stack.last().copied() == Some(ch) {
                    stack.pop();
                }
            }
            _ => {}
        }
    }

    let mut out = input.to_owned();
    if in_string {
        out.push('"');
    }
    while let Some(closing) = stack.pop() {
        out.push(closing);
    }
    out
}

/// Renders a concise, small-model-friendly summary of the expected JSON parameters.
pub fn compact_schema_hint(schema: &Value) -> String {
    let Some(obj) = schema.as_object() else {
        return String::new();
    };
    let Some(props) = obj.get("properties").and_then(Value::as_object) else {
        return String::new();
    };
    let required: std::collections::HashSet<&str> = obj
        .get("required")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    let mut fields = Vec::new();
    for (name, prop_schema) in props {
        let ty = prop_schema
            .get("type")
            .map(describe_type)
            .unwrap_or_else(|| "any".to_owned());
        let mut desc = if required.contains(name.as_str()) {
            format!("{name} ({ty}, obrigatório)")
        } else {
            format!("{name} ({ty})")
        };
        if let Some(Value::Array(allowed)) = prop_schema.get("enum") {
            let options: Vec<String> = allowed
                .iter()
                .take(6)
                .map(|v| v.to_string())
                .collect();
            if !options.is_empty() {
                desc.push_str(&format!(" [opções: {}]", options.join(", ")));
            }
        }
        fields.push(desc);
    }
    if fields.is_empty() {
        String::new()
    } else {
        format!("Parâmetros esperados: {}.", fields.join(", "))
    }
}

/// Suggests the closest registered tool name for an unknown tool call.
pub fn suggest_tool_name(requested: &str, available: &[String]) -> Option<String> {
    let req = requested.trim().to_ascii_lowercase();
    if req.is_empty() || available.is_empty() {
        return None;
    }

    // Exact case-insensitive or substring match first.
    if let Some(exact) = available.iter().find(|name| name.to_ascii_lowercase() == req) {
        return Some(exact.clone());
    }
    if let Some(sub) = available
        .iter()
        .find(|name| name.to_ascii_lowercase().contains(&req) || req.contains(&name.to_ascii_lowercase()))
    {
        return Some(sub.clone());
    }

    let mut best: Option<(usize, &String)> = None;
    for candidate in available {
        let dist = levenshtein(&req, &candidate.to_ascii_lowercase());
        if dist <= 3 && best.is_none_or(|(best_dist, _)| dist < best_dist) {
            best = Some((dist, candidate));
        }
    }
    best.map(|(_, name)| name.clone())
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0; b_chars.len() + 1];

    for (i, &ca) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1)
                .min(curr[j] + 1)
                .min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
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
        let mut reason = violations
            .iter()
            .map(|violation| violation.to_string())
            .collect::<Vec<_>>()
            .join("; ");
        let hint = compact_schema_hint(schema);
        if !hint.is_empty() {
            reason.push_str(". ");
            reason.push_str(&hint);
        }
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

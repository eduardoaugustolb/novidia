//! Runtime values of the PTC expression language.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::Value as JsonValue;

use crate::parser::Stmt;

/// Value manipulated by the evaluator.
#[derive(Clone, Debug)]
pub(crate) enum Value {
    /// `null`
    Null,
    /// Boolean.
    Bool(bool),
    /// Number.
    Number(f64),
    /// String.
    Text(String),
    /// List of values.
    List(Vec<Value>),
    /// Map of values, ordered by key.
    Map(BTreeMap<String, Value>),
    /// Function defined by the program.
    Function(Arc<UserFunction>),
}

/// Function defined by the program.
#[derive(Clone, Debug)]
pub(crate) struct UserFunction {
    /// Parameter names.
    pub params: Vec<String>,
    /// Body statements.
    pub body: Vec<Stmt>,
    /// Environment captured at definition time.
    pub captured: Arc<Mutex<Env>>,
}

/// Environment of one program.
#[derive(Clone, Debug, Default)]
pub(crate) struct Env {
    /// Variables visible to the program.
    pub vars: BTreeMap<String, Value>,
}

impl Env {
    /// Reads one variable.
    pub(crate) fn get(&self, name: &str) -> Option<&Value> {
        self.vars.get(name)
    }

    /// Declares or replaces one variable.
    pub(crate) fn set(&mut self, name: &str, value: Value) {
        self.vars.insert(name.to_owned(), value);
    }
}

/// Converts a runtime value into JSON, when the value can cross the boundary.
pub(crate) fn to_json(value: &Value) -> Option<JsonValue> {
    match value {
        Value::Null => Some(JsonValue::Null),
        Value::Bool(flag) => Some(JsonValue::Bool(*flag)),
        Value::Number(number) => {
            if number.is_finite()
                && number.fract() == 0.0
                && number.abs() < 9.007_199_254_740_992e15
            {
                let integer = *number as i64;
                return Some(JsonValue::Number(integer.into()));
            }
            serde_json::Number::from_f64(*number)
                .map(JsonValue::Number)
                .or_else(|| Some(JsonValue::String(number.to_string())))
        }
        Value::Text(text) => Some(JsonValue::String(text.clone())),
        Value::List(items) => {
            let mut rendered = Vec::with_capacity(items.len());
            for item in items {
                rendered.push(to_json(item)?);
            }
            Some(JsonValue::Array(rendered))
        }
        Value::Map(entries) => {
            let mut rendered = serde_json::Map::new();
            for (key, item) in entries {
                rendered.insert(key.clone(), to_json(item)?);
            }
            Some(JsonValue::Object(rendered))
        }
        Value::Function(_) => None,
    }
}

/// Converts JSON into a runtime value.
pub(crate) fn from_json(value: &JsonValue) -> Value {
    match value {
        JsonValue::Null => Value::Null,
        JsonValue::Bool(flag) => Value::Bool(*flag),
        JsonValue::Number(number) => Value::Number(number.as_f64().unwrap_or_default()),
        JsonValue::String(text) => Value::Text(text.clone()),
        JsonValue::Array(items) => Value::List(items.iter().map(from_json).collect()),
        JsonValue::Object(entries) => Value::Map(
            entries
                .iter()
                .map(|(key, item)| (key.clone(), from_json(item)))
                .collect(),
        ),
    }
}

/// Renders a value for the program output.
pub(crate) fn render(value: &Value) -> String {
    match value {
        Value::Text(text) => text.clone(),
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => render_number(*number),
        Value::List(_) | Value::Map(_) => to_json(value)
            .and_then(|json| serde_json::to_string(&json).ok())
            .unwrap_or_else(|| "<value>".to_owned()),
        Value::Function(_) => "[function]".to_owned(),
    }
}

/// Renders a number without a trailing `.0` for whole values.
pub(crate) fn render_number(number: f64) -> String {
    if number.is_finite() && number.fract() == 0.0 && number.abs() < 1e15 {
        format!("{}", number as i64)
    } else {
        format!("{number}")
    }
}

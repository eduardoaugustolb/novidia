//! JSON Schema mapping for MCP tools.
//!
//! The MCP protocol carries tool schemas as plain JSON Schema documents.
//! This module gives them a typed shape the agent crate can consume without
//! depending on the MCP crate, while keeping every keyword it does not know
//! in [`JsonSchema::extra`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::hash::public_tool_name;
use crate::types::Tool;

/// A JSON Schema document, reduced to the keywords the agent uses.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct JsonSchema {
    /// The `type` keyword.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub schema_type: Option<String>,
    /// The `title` keyword.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The `description` keyword.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The `properties` keyword.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, JsonSchema>,
    /// The `required` keyword.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required: Vec<String>,
    /// The `items` keyword.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Box<JsonSchema>>,
    /// The `enum` keyword.
    #[serde(rename = "enum", default, skip_serializing_if = "Option::is_none")]
    pub enum_values: Option<Vec<Value>>,
    /// The `default` keyword.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    /// The `additionalProperties` keyword, either a boolean or a schema.
    #[serde(
        rename = "additionalProperties",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub additional_properties: Option<Value>,
    /// The `format` keyword.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// The `anyOf` keyword.
    #[serde(rename = "anyOf", default, skip_serializing_if = "Option::is_none")]
    pub any_of: Option<Vec<JsonSchema>>,
    /// The `oneOf` keyword.
    #[serde(rename = "oneOf", default, skip_serializing_if = "Option::is_none")]
    pub one_of: Option<Vec<JsonSchema>>,
    /// The `allOf` keyword.
    #[serde(rename = "allOf", default, skip_serializing_if = "Option::is_none")]
    pub all_of: Option<Vec<JsonSchema>>,
    /// The `$ref` keyword.
    #[serde(rename = "$ref", default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// Every keyword this structure does not model explicitly.
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

impl JsonSchema {
    /// Read a schema from its JSON representation.
    pub fn from_value(value: &Value) -> Self {
        let Some(object) = value.as_object() else {
            return JsonSchema::default();
        };
        let mut schema = JsonSchema::default();
        for (keyword, item) in object {
            match keyword.as_str() {
                "type" => schema.schema_type = item.as_str().map(str::to_string),
                "title" => schema.title = item.as_str().map(str::to_string),
                "description" => schema.description = item.as_str().map(str::to_string),
                "format" => schema.format = item.as_str().map(str::to_string),
                "$ref" => schema.reference = item.as_str().map(str::to_string),
                "properties" => {
                    if let Some(properties) = item.as_object() {
                        for (name, property) in properties {
                            schema
                                .properties
                                .insert(name.clone(), JsonSchema::from_value(property));
                        }
                    }
                }
                "required" => {
                    if let Some(required) = item.as_array() {
                        schema.required = required
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect();
                    }
                }
                "items" => schema.items = Some(Box::new(JsonSchema::from_value(item))),
                "enum" => {
                    if let Some(values) = item.as_array() {
                        schema.enum_values = Some(values.clone());
                    }
                }
                "default" => schema.default = Some(item.clone()),
                "additionalProperties" => schema.additional_properties = Some(item.clone()),
                "anyOf" => schema.any_of = schema_list(item),
                "oneOf" => schema.one_of = schema_list(item),
                "allOf" => schema.all_of = schema_list(item),
                _ => {
                    schema.extra.insert(keyword.clone(), item.clone());
                }
            }
        }
        schema
    }

    /// Render the schema back to JSON.
    pub fn to_value(&self) -> Value {
        let mut map = serde_json::Map::new();
        if let Some(schema_type) = &self.schema_type {
            map.insert("type".to_string(), Value::String(schema_type.clone()));
        }
        if let Some(title) = &self.title {
            map.insert("title".to_string(), Value::String(title.clone()));
        }
        if let Some(description) = &self.description {
            map.insert(
                "description".to_string(),
                Value::String(description.clone()),
            );
        }
        if !self.properties.is_empty() {
            let mut properties = serde_json::Map::new();
            for (name, property) in &self.properties {
                properties.insert(name.clone(), property.to_value());
            }
            map.insert("properties".to_string(), Value::Object(properties));
        }
        if !self.required.is_empty() {
            map.insert(
                "required".to_string(),
                Value::Array(
                    self.required
                        .iter()
                        .map(|name| Value::String(name.clone()))
                        .collect(),
                ),
            );
        }
        if let Some(items) = &self.items {
            map.insert("items".to_string(), items.to_value());
        }
        if let Some(values) = &self.enum_values {
            map.insert("enum".to_string(), Value::Array(values.clone()));
        }
        if let Some(default) = &self.default {
            map.insert("default".to_string(), default.clone());
        }
        if let Some(additional) = &self.additional_properties {
            map.insert("additionalProperties".to_string(), additional.clone());
        }
        if let Some(format) = &self.format {
            map.insert("format".to_string(), Value::String(format.clone()));
        }
        if let Some(values) = &self.any_of {
            map.insert("anyOf".to_string(), schema_list_value(values));
        }
        if let Some(values) = &self.one_of {
            map.insert("oneOf".to_string(), schema_list_value(values));
        }
        if let Some(values) = &self.all_of {
            map.insert("allOf".to_string(), schema_list_value(values));
        }
        if let Some(reference) = &self.reference {
            map.insert("$ref".to_string(), Value::String(reference.clone()));
        }
        for (keyword, item) in &self.extra {
            map.insert(keyword.clone(), item.clone());
        }
        Value::Object(map)
    }

    /// The names of the required properties.
    pub fn required_properties(&self) -> &[String] {
        &self.required
    }
}

fn schema_list(value: &Value) -> Option<Vec<JsonSchema>> {
    let items = value.as_array()?;
    Some(items.iter().map(JsonSchema::from_value).collect())
}

fn schema_list_value(values: &[JsonSchema]) -> Value {
    Value::Array(values.iter().map(JsonSchema::to_value).collect())
}

/// The schema of one MCP tool, ready for the agent tool registry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpToolSchema {
    /// Name of the server that owns the tool.
    pub server: String,
    /// Name of the tool on the server.
    pub name: String,
    /// Model-facing name of the tool.
    pub public_name: String,
    /// Description shown to the model.
    pub description: String,
    /// Schema of the tool arguments.
    pub input_schema: JsonSchema,
    /// Schema of the structured output, when the server advertises one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<JsonSchema>,
}

impl McpToolSchema {
    /// Map one listed tool of a server.
    pub fn from_tool(server: &str, tool: &Tool) -> Self {
        McpToolSchema {
            server: server.to_string(),
            name: tool.name.clone(),
            public_name: public_tool_name(server, &tool.name),
            description: tool.description.clone().unwrap_or_default(),
            input_schema: JsonSchema::from_value(&tool.input_schema),
            output_schema: tool.output_schema.as_ref().map(JsonSchema::from_value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::JsonSchema;
    use serde_json::json;

    #[test]
    fn a_schema_keeps_the_keywords_it_does_not_model() {
        let value = json!({
            "type": "object",
            "properties": { "value": { "type": "string" } },
            "required": ["value"],
            "additionalProperties": false,
            "$comment": "kept"
        });
        let schema = JsonSchema::from_value(&value);
        assert_eq!(schema.schema_type.as_deref(), Some("object"));
        assert_eq!(schema.required, vec!["value".to_string()]);
        assert_eq!(schema.additional_properties, Some(json!(false)));
        assert_eq!(schema.extra.get("$comment"), Some(&json!("kept")));
        assert_eq!(schema.to_value(), value);
    }
}

//! Model Context Protocol data types.
//!
//! The names follow the protocol specification so that the JSON exchanged on
//! the wire can be parsed directly with serde.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{McpError, McpResult};

/// Protocol version implemented by this crate.
pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// Protocol versions this client is willing to negotiate, newest first.
pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// Name and version of an MCP implementation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Implementation {
    /// Implementation name.
    pub name: String,
    /// Implementation version.
    pub version: String,
    /// Optional human-readable title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Whether the peer may send `notifications/*_list_changed`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListChangedCapability {
    /// Whether list-changed notifications are supported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_changed: Option<bool>,
}

/// Server capability: tool listing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolsCapability {
    /// Whether the server notifies about tool list changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_changed: Option<bool>,
}

/// Server capability: resource listing and subscription.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourcesCapability {
    /// Whether the server supports resource subscriptions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscribe: Option<bool>,
    /// Whether the server notifies about resource list changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_changed: Option<bool>,
}

/// Server capability: prompt listing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptsCapability {
    /// Whether the server notifies about prompt list changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_changed: Option<bool>,
}

/// Server capability: roots.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootsCapability {
    /// Whether the server notifies about root list changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_changed: Option<bool>,
}

/// Server capability: logging.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoggingCapability {
    /// Whether the server accepts `logging/setLevel`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_level: Option<bool>,
}

/// Capabilities advertised by the server during `initialize`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerCapabilities {
    /// Tool listing support.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<ToolsCapability>,
    /// Resource listing and reading support.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<ResourcesCapability>,
    /// Prompt listing and reading support.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompts: Option<PromptsCapability>,
    /// Root listing support (server asks the client for roots).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roots: Option<RootsCapability>,
    /// Logging support.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logging: Option<LoggingCapability>,
    /// Sampling support: the server may ask the client to sample an LLM.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampling: Option<Value>,
    /// Completion support.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completions: Option<Value>,
    /// Experimental, non-standard capabilities.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub experimental: Option<Value>,
}

impl ServerCapabilities {
    /// Whether the server advertises tool listing.
    pub fn supports_tools(&self) -> bool {
        self.tools.is_some()
    }

    /// Whether the server advertises resource listing.
    pub fn supports_resources(&self) -> bool {
        self.resources.is_some()
    }

    /// Whether the server advertises prompt listing.
    pub fn supports_prompts(&self) -> bool {
        self.prompts.is_some()
    }

    /// Whether the server may ask the client to sample an LLM.
    pub fn supports_sampling(&self) -> bool {
        self.sampling.is_some()
    }

    /// Whether the server supports argument completion.
    pub fn supports_completions(&self) -> bool {
        self.completions.is_some()
    }
}

/// Capabilities advertised by this client during `initialize`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientCapabilities {
    /// The client exposes roots to the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roots: Option<RootsCapability>,
    /// The client can run sampling requests on behalf of the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampling: Option<Value>,
    /// Experimental, non-standard capabilities.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub experimental: Option<Value>,
}

/// Result of the `initialize` handshake.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InitializeResult {
    /// Protocol version the server chose.
    #[serde(rename = "protocolVersion")]
    pub protocol_version: String,
    /// Capabilities the server advertises.
    #[serde(default)]
    pub capabilities: ServerCapabilities,
    /// Server identity.
    #[serde(rename = "serverInfo")]
    pub server_info: Implementation,
    /// Optional usage instructions from the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

/// Annotations advertised by a tool.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolAnnotations {
    /// Free-form display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Whether the tool only reads data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only_hint: Option<bool>,
    /// Whether the tool changes its environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destructive_hint: Option<bool>,
    /// Whether the tool is idempotent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotent_hint: Option<bool>,
    /// Whether the tool may open world resources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_world_hint: Option<bool>,
}

/// One tool advertised by the server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tool {
    /// Tool name, unique inside the server.
    pub name: String,
    /// Human-readable title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Description shown to the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// JSON Schema of the tool arguments.
    #[serde(rename = "inputSchema", default = "empty_object_schema")]
    pub input_schema: Value,
    /// JSON Schema of the structured output, when the server advertises one.
    #[serde(
        rename = "outputSchema",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub output_schema: Option<Value>,
    /// Optional tool annotations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotations: Option<ToolAnnotations>,
}

/// An empty JSON object schema, used when a server omits `inputSchema`.
pub fn empty_object_schema() -> Value {
    serde_json::json!({ "type": "object" })
}

/// One resource advertised by the server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Resource {
    /// Resource URI.
    pub uri: String,
    /// Resource name.
    pub name: String,
    /// Human-readable title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Description shown to the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// MIME type of the resource contents.
    #[serde(rename = "mimeType", default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Size of the resource in bytes, when the server knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

/// One resource template advertised by the server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResourceTemplate {
    /// URI template, as in RFC 6570.
    #[serde(rename = "uriTemplate")]
    pub uri_template: String,
    /// Template name.
    pub name: String,
    /// Human-readable title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Description shown to the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// MIME type of the resources produced by the template.
    #[serde(rename = "mimeType", default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

/// Contents of a resource, in text or binary form.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResourceContents {
    /// Resource URI.
    pub uri: String,
    /// MIME type of the contents.
    #[serde(rename = "mimeType", default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Text contents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Base64-encoded binary contents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
}

/// One argument of a prompt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PromptArgument {
    /// Argument name.
    pub name: String,
    /// Description shown to the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Whether the argument must be supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
}

/// One prompt advertised by the server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Prompt {
    /// Prompt name, unique inside the server.
    pub name: String,
    /// Human-readable title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Description shown to the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Arguments the prompt accepts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Vec<PromptArgument>>,
}

/// Role of a prompt message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageRole {
    /// Message authored by the user.
    User,
    /// Message authored by the model.
    Assistant,
}

/// One message of a prompt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PromptMessage {
    /// Author of the message.
    pub role: MessageRole,
    /// Message content.
    pub content: ContentBlock,
}

/// A content block of a tool result, a prompt message or a sampling answer.
///
/// Unknown block types are preserved verbatim so that a server extension is
/// never silently dropped.
#[derive(Debug, Clone, PartialEq)]
pub enum ContentBlock {
    /// Plain text.
    Text {
        /// The text.
        text: String,
        /// Optional annotations.
        annotations: Option<Value>,
    },
    /// Base64-encoded image.
    Image {
        /// Base64 payload.
        data: String,
        /// MIME type.
        mime_type: String,
    },
    /// Base64-encoded audio.
    Audio {
        /// Base64 payload.
        data: String,
        /// MIME type.
        mime_type: String,
    },
    /// Embedded resource contents.
    Resource {
        /// The resource.
        resource: ResourceContents,
    },
    /// Link to a resource.
    ResourceLink {
        /// Resource URI.
        uri: String,
        /// Resource name.
        name: String,
        /// MIME type.
        mime_type: Option<String>,
        /// Description.
        description: Option<String>,
    },
    /// A block type this client does not know.
    Unknown {
        /// The raw block.
        raw: Value,
    },
}

impl ContentBlock {
    /// Build a text block.
    pub fn text(text: impl Into<String>) -> Self {
        ContentBlock::Text {
            text: text.into(),
            annotations: None,
        }
    }

    /// The text of a text block, or an empty string for other blocks.
    pub fn as_text(&self) -> &str {
        match self {
            ContentBlock::Text { text, .. } => text,
            _ => "",
        }
    }

    /// Parse one block from its JSON representation.
    pub fn from_value(value: Value) -> McpResult<Self> {
        let block_type = value
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| McpError::Protocol(format!("content block has no type: {value}")))?;
        match block_type {
            "text" => {
                let text = value.get("text").and_then(Value::as_str).ok_or_else(|| {
                    McpError::Protocol("text content block has no text".to_string())
                })?;
                Ok(ContentBlock::Text {
                    text: text.to_string(),
                    annotations: value.get("annotations").cloned(),
                })
            }
            "image" => Ok(ContentBlock::Image {
                data: string_field(&value, "data")?,
                mime_type: string_field(&value, "mimeType")?,
            }),
            "audio" => Ok(ContentBlock::Audio {
                data: string_field(&value, "data")?,
                mime_type: string_field(&value, "mimeType")?,
            }),
            "resource" => {
                let resource: ResourceContents =
                    serde_json::from_value(value.get("resource").cloned().unwrap_or(Value::Null))
                        .map_err(|error| McpError::Serialization(error.to_string()))?;
                Ok(ContentBlock::Resource { resource })
            }
            "resource_link" => Ok(ContentBlock::ResourceLink {
                uri: string_field(&value, "uri")?,
                name: string_field(&value, "name")?,
                mime_type: optional_string(&value, "mimeType"),
                description: optional_string(&value, "description"),
            }),
            _ => Ok(ContentBlock::Unknown { raw: value }),
        }
    }

    /// Render the block back to JSON.
    pub fn to_value(&self) -> Value {
        match self {
            ContentBlock::Text { text, annotations } => {
                let mut map = serde_json::Map::new();
                map.insert("type".to_string(), Value::String("text".to_string()));
                map.insert("text".to_string(), Value::String(text.clone()));
                if let Some(annotations) = annotations {
                    map.insert("annotations".to_string(), annotations.clone());
                }
                Value::Object(map)
            }
            ContentBlock::Image { data, mime_type } => serde_json::json!({
                "type": "image",
                "data": data,
                "mimeType": mime_type,
            }),
            ContentBlock::Audio { data, mime_type } => serde_json::json!({
                "type": "audio",
                "data": data,
                "mimeType": mime_type,
            }),
            ContentBlock::Resource { resource } => serde_json::json!({
                "type": "resource",
                "resource": resource,
            }),
            ContentBlock::ResourceLink {
                uri,
                name,
                mime_type,
                description,
            } => {
                let mut map = serde_json::Map::new();
                map.insert(
                    "type".to_string(),
                    Value::String("resource_link".to_string()),
                );
                map.insert("uri".to_string(), Value::String(uri.clone()));
                map.insert("name".to_string(), Value::String(name.clone()));
                if let Some(mime_type) = mime_type {
                    map.insert("mimeType".to_string(), Value::String(mime_type.clone()));
                }
                if let Some(description) = description {
                    map.insert(
                        "description".to_string(),
                        Value::String(description.clone()),
                    );
                }
                Value::Object(map)
            }
            ContentBlock::Unknown { raw } => raw.clone(),
        }
    }
}

impl Serialize for ContentBlock {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.to_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ContentBlock {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        ContentBlock::from_value(value).map_err(serde::de::Error::custom)
    }
}

/// Result of `tools/call`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CallToolResult {
    /// Content blocks returned by the tool.
    #[serde(default)]
    pub content: Vec<ContentBlock>,
    /// Structured output, when the tool advertises an output schema.
    #[serde(
        rename = "structuredContent",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub structured_content: Option<Value>,
    /// Whether the tool reported a failure.
    #[serde(rename = "isError", default)]
    pub is_error: bool,
}

impl CallToolResult {
    /// Concatenate the text blocks of the result.
    pub fn text(&self) -> String {
        self.content
            .iter()
            .map(ContentBlock::as_text)
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Result of `prompts/get`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GetPromptResult {
    /// Optional prompt description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Prompt messages.
    #[serde(default)]
    pub messages: Vec<PromptMessage>,
}

/// Result of `resources/read`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadResourceResult {
    /// Resource contents.
    #[serde(default)]
    pub contents: Vec<ResourceContents>,
}

/// A filesystem root exposed to the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Root {
    /// Root URI, usually a `file://` URI.
    pub uri: String,
    /// Human-readable name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Result of the `roots/list` request the server sends to the client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListRootsResult {
    /// The roots exposed by the client.
    pub roots: Vec<Root>,
}

/// A `sampling/createMessage` request sent by the server.
#[derive(Debug, Clone, PartialEq)]
pub struct SamplingRequest {
    /// The messages the server wants the model to answer.
    pub messages: Vec<PromptMessage>,
    /// Maximum number of tokens the server accepts.
    pub max_tokens: u64,
    /// Optional system prompt.
    pub system_prompt: Option<String>,
    /// Model hint.
    pub model: Option<String>,
    /// Sampling hints.
    pub metadata: Option<Value>,
}

/// The answer to a `sampling/createMessage` request.
#[derive(Debug, Clone, PartialEq)]
pub struct SamplingResponse {
    /// Role of the produced message.
    pub role: MessageRole,
    /// The produced content.
    pub content: ContentBlock,
    /// Model that produced the message.
    pub model: Option<String>,
    /// Why sampling stopped.
    pub stop_reason: Option<String>,
}

impl SamplingResponse {
    /// Build a text answer.
    pub fn text(text: impl Into<String>) -> Self {
        SamplingResponse {
            role: MessageRole::Assistant,
            content: ContentBlock::text(text),
            model: None,
            stop_reason: None,
        }
    }
}

/// Reference used by `completion/complete`.
///
/// The protocol encodes it as `{"type": "ref/prompt", "name": …}` or
/// `{"type": "ref/resource", "uri": …}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionReference {
    /// Reference kind, for example `ref/prompt`.
    #[serde(rename = "type")]
    pub reference_type: String,
    /// Prompt name, for a prompt reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Resource URI, for a resource reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
}

impl CompletionReference {
    /// Reference to a prompt argument.
    pub fn prompt(name: impl Into<String>) -> Self {
        CompletionReference {
            reference_type: "ref/prompt".to_string(),
            name: Some(name.into()),
            uri: None,
        }
    }

    /// Reference to a resource template argument.
    pub fn resource(uri: impl Into<String>) -> Self {
        CompletionReference {
            reference_type: "ref/resource".to_string(),
            name: None,
            uri: Some(uri.into()),
        }
    }
}

/// Argument being completed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionArgument {
    /// Argument name.
    pub name: String,
    /// Value typed so far.
    pub value: String,
}

/// One completion suggestion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Completion {
    /// Suggested values.
    pub values: Vec<String>,
    /// Total number of suggestions, when the server truncates the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// Whether more suggestions exist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_more: Option<bool>,
}

/// Result of `completion/complete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompleteResult {
    /// The suggestions.
    pub completion: Completion,
}

/// Paginated list of tools.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ListToolsResult {
    /// The tools of this page.
    #[serde(default)]
    pub tools: Vec<Tool>,
    /// Cursor of the next page.
    #[serde(
        rename = "nextCursor",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub next_cursor: Option<String>,
}

/// Paginated list of resources.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ListResourcesResult {
    /// The resources of this page.
    #[serde(default)]
    pub resources: Vec<Resource>,
    /// Cursor of the next page.
    #[serde(
        rename = "nextCursor",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub next_cursor: Option<String>,
}

/// Paginated list of resource templates.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ListResourceTemplatesResult {
    /// The templates of this page.
    #[serde(rename = "resourceTemplates", default)]
    pub resource_templates: Vec<ResourceTemplate>,
    /// Cursor of the next page.
    #[serde(
        rename = "nextCursor",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub next_cursor: Option<String>,
}

/// Paginated list of prompts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ListPromptsResult {
    /// The prompts of this page.
    #[serde(default)]
    pub prompts: Vec<Prompt>,
    /// Cursor of the next page.
    #[serde(
        rename = "nextCursor",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub next_cursor: Option<String>,
}

fn string_field(value: &Value, field: &str) -> McpResult<String> {
    value
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| McpError::Protocol(format!("content block has no `{field}` field")))
}

fn optional_string(value: &Value, field: &str) -> Option<String> {
    value.get(field).and_then(Value::as_str).map(str::to_string)
}

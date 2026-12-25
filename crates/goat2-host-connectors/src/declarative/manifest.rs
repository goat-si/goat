//! `connector.json` version 1: what a declarative connector is, as data.
//!
//! One tool is one HTTP request with the arguments put into its path, query or body, and one mapping of the answer.
//! [super::validate] holds the rules; a definition is only used once it passed them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// The only accepted `schemaVersion`.
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectorDefinition {
    pub schema_version: u32,
    pub id: String,
    pub display_name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Scheme, host, port and path every request starts with.
    pub base_url: String,
    pub auth: AuthSpec,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<SecretSlot>,
    /// Fixed headers of every request. Credentials belong in `auth`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    pub tools: Vec<ToolDefinition>,
}

/// How a request proves who is calling. Each `secret` names a slot of [ConnectorDefinition::secrets].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AuthSpec {
    None {},
    Bearer {
        secret: String,
    },
    Header {
        header: String,
        secret: String,
    },
    Basic {
        username: String,
        secret: String,
    },
    /// Signs the body the way GOAT's own outbound webhooks do.
    Hmac {
        secret: String,
    },
    /// Sign-in with Microsoft. Only GOAT's own definitions may use it.
    Microsoft {
        tenant: String,
        scopes: Vec<String>,
    },
}

impl AuthSpec {
    /// The secret slot this sign-in reads.
    pub fn secret(&self) -> Option<&str> {
        match self {
            Self::Bearer { secret }
            | Self::Header { secret, .. }
            | Self::Basic { secret, .. }
            | Self::Hmac { secret } => Some(secret),
            Self::None {} | Self::Microsoft { .. } => None,
        }
    }

    /// Whether the person signs in through a browser.
    pub fn is_oauth(&self) -> bool {
        matches!(self, Self::Microsoft { .. })
    }
}

/// A secret the person enters after the install. The value is never part of a definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretSlot {
    pub name: String,
    pub label: String,
}

/// What a tool does to the service, checked against its method and name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolEffect {
    Read,
    Write,
    /// Reaches other people: a message, a post, an invitation.
    ExternalSend,
    Destructive,
    /// Sends a mail draft a person approved. Only GOAT's own definitions may use it.
    EmailDraftSend,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub effect: ToolEffect,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub input: BTreeMap<String, InputSpec>,
    /// The input that says who or what an `external_send` reaches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub request: RequestSpec,
    #[serde(default, skip_serializing_if = "ResponseSpec::is_empty")]
    pub response: ResponseSpec,
    /// Called by the host itself, never listed or open to an agent. Only for GOAT's own definitions.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub host_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputType {
    String,
    Integer,
    Number,
    Boolean,
    StringList,
    /// Any JSON object. Only as a whole value of a JSON body.
    Object,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputFormat {
    /// Several path segments. Only for GET.
    Path,
    Email,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InputSpec {
    #[serde(rename = "type")]
    pub kind: InputType,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, rename = "enum", skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<InputFormat>,
}

impl InputSpec {
    /// Whether a call always has a value for this input.
    pub fn always_present(&self) -> bool {
        self.required || self.default.is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl HttpMethod {
    pub fn as_reqwest(self) -> reqwest::Method {
        match self {
            Self::Get => reqwest::Method::GET,
            Self::Post => reqwest::Method::POST,
            Self::Put => reqwest::Method::PUT,
            Self::Patch => reqwest::Method::PATCH,
            Self::Delete => reqwest::Method::DELETE,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestSpec {
    pub method: HttpMethod,
    /// Appended to the base URL: empty, or starting with `/`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alternate_path: Option<AlternatePath>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub query: BTreeMap<String, String>,
    /// An `object` input whose entries become query parameters. Only for GET.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<BodySpec>,
}

/// The path used in place of [RequestSpec::path] when the call has the input `when`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AlternatePath {
    pub when: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum BodySpec {
    Json(Value),
    Html(String),
}

/// How the answer becomes the tool's result. Empty returns it as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResponseSpec {
    /// JSONPath of the entries of a list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<String>,
    /// Output name to JSONPath, read in each entry of `items` or in the whole answer.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, String>,
}

impl ResponseSpec {
    pub fn is_empty(&self) -> bool {
        self.items.is_none() && self.fields.is_empty()
    }
}

impl ToolDefinition {
    /// The JSON Schema agents see for the arguments.
    pub fn input_schema(&self) -> Value {
        let mut properties = Map::new();
        for (name, input) in &self.input {
            let mut schema = match input.kind {
                InputType::String => json!({ "type": "string" }),
                InputType::Integer => json!({ "type": "integer" }),
                InputType::Number => json!({ "type": "number" }),
                InputType::Boolean => json!({ "type": "boolean" }),
                InputType::StringList => json!({ "type": "array", "items": { "type": "string" } }),
                InputType::Object => json!({ "type": "object" }),
            };
            if !input.description.is_empty() {
                schema["description"] = json!(input.description);
            }
            if !input.choices.is_empty() {
                schema["enum"] = json!(input.choices);
            }
            if let Some(default) = &input.default {
                schema["default"] = default.clone();
            }
            properties.insert(name.clone(), schema);
        }
        let required: Vec<&String> = self
            .input
            .iter()
            .filter(|(_, i)| i.required)
            .map(|(n, _)| n)
            .collect();
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        })
    }

    /// The tool as `tools/list` shows it.
    pub fn listing(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": self.input_schema(),
            "annotations": {
                "readOnlyHint": self.effect == ToolEffect::Read,
                "destructiveHint": self.effect == ToolEffect::Destructive,
                "openWorldHint": true,
            },
        })
    }
}

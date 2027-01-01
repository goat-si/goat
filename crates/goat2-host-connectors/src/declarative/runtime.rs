//! Answers MCP requests for a declarative connector.
//!
//! [DeclarativeRuntime::prepare] checks the arguments, the credential and the address and builds every request;
//! [PreparedCalls::dispatch] sends them. The gateway spends a person's approval between the two, so an approval is never
//! used up by a call that could not be sent.

use base64::Engine as _;
use goat2_host_gateway::gateway::outbound_webhooks::{
    SIGNATURE_HEADER, TIMESTAMP_HEADER, sign_payload,
};
use goat2_host_gateway::gateway::webhooks::WebhookSecret;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::{Map, Value, json};
use zeroize::Zeroizing;

use super::arguments;
use super::jsonpath::JsonPath;
use super::manifest::{AuthSpec, BodySpec, InputFormat, ResponseSpec, ToolDefinition, ToolEffect};
use super::net::{Answer, NetError, Network, Outgoing};
use super::store::Connector;
use super::template::{self, Arguments};

/// Most calls in one JSON-RPC batch.
pub const MAX_BATCH: usize = 16;
const MAX_ERROR_EXCERPT_CHARS: usize = 1_000;
const PROTOCOL_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Who is calling: an agent through the gateway, or the host for its own checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Agent,
    Host,
}

/// What the request proves itself with. Only the field the definition's sign-in needs is read.
#[derive(Default)]
pub struct Credentials {
    pub secret: Option<Zeroizing<String>>,
    pub access_token: Option<Zeroizing<String>>,
}

#[derive(Clone, Default)]
pub struct DeclarativeRuntime {
    network: Network,
}

/// Requests that passed every check, in the order they were asked for.
pub struct PreparedCalls {
    items: Vec<Item>,
    batch: bool,
    oauth: bool,
    changes: bool,
}

enum Item {
    /// Answered without asking the service.
    Ready(Value),
    Call {
        id: Value,
        response: ResponseSpec,
        outgoing: Box<Outgoing>,
    },
}

/// What the caller gets back.
#[derive(Debug, PartialEq)]
pub enum Exchange {
    Answer(Value),
    /// Only notifications: nothing to answer.
    Accepted,
    /// The service refused the access token before anything was done.
    SignInExpired,
}

impl DeclarativeRuntime {
    pub fn new(network: Network) -> Self {
        Self { network }
    }

    pub fn network(&self) -> &Network {
        &self.network
    }

    /// Checks a JSON-RPC request and builds what has to be sent. `Err` is the finished answer of a request of which
    /// nothing will be sent: one refused call refuses the whole batch.
    pub async fn prepare(
        &self,
        connector: &Connector,
        credentials: &Credentials,
        access: Access,
        payload: &Value,
    ) -> Result<PreparedCalls, Value> {
        let (requests, batch): (Vec<&Value>, bool) = match payload {
            Value::Array(items) => (items.iter().collect(), true),
            other => (vec![other], false),
        };
        let refuse_all = |message: &str| {
            let answers = requests
                .iter()
                .filter_map(|r| r.get("id").filter(|id| !id.is_null()))
                .map(|id| tool_error(id, message));
            finish(answers.collect(), batch)
        };
        if requests.len() > MAX_BATCH {
            return Err(refuse_all(
                "Too many calls in one request. Nothing was sent.",
            ));
        }
        // Without an ID nobody could be told what happened, and an approval would be spent on nothing.
        if requests.iter().any(|r| {
            r.get("method").and_then(Value::as_str) == Some("tools/call")
                && r.get("id").is_none_or(Value::is_null)
        }) {
            return Err(json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32600, "message": "A tool call needs an id. Nothing was sent." },
            }));
        }
        // Other changes wait for this one, so it must not come with a row of slow reads.
        let changes = connector.changes_something(payload);
        let calls = requests
            .iter()
            .filter(|r| r.get("method").and_then(Value::as_str) == Some("tools/call"));
        if changes && calls.count() > 1 {
            return Err(refuse_all(
                "Send a call that changes something on its own. Nothing was sent.",
            ));
        }
        let mut items = Vec::new();
        let mut refused = Vec::new();
        for request in &requests {
            // Without an ID this is a notification, or an answer to a question nobody asked.
            let Some(id) = request.get("id").filter(|id| !id.is_null()) else {
                continue;
            };
            let Some(method) = request.get("method").and_then(Value::as_str) else {
                continue;
            };
            let ready = |answer| Item::Ready(answer);
            items.push(match method {
                "initialize" => ready(result(id, initialize(connector, request))),
                "ping" => ready(result(id, json!({}))),
                "tools/list" => ready(result(id, list_tools(connector))),
                "tools/call" => {
                    match self.prepare_call(connector, credentials, access, request).await {
                        Ok((response, outgoing)) => Item::Call {
                            id: id.clone(),
                            response,
                            outgoing: Box::new(outgoing),
                        },
                        Err(message) => {
                            refused.push(id);
                            ready(tool_error(id, &message))
                        }
                    }
                }
                _ => ready(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": "This connector does not support that method." },
                })),
            });
        }
        if !refused.is_empty() {
            let answers = items.into_iter().map(|item| match item {
                Item::Ready(answer) => answer,
                Item::Call { id, .. } => tool_error(
                    &id,
                    "Not sent, because another call in this request was refused.",
                ),
            });
            return Err(finish(answers.collect(), batch));
        }
        Ok(PreparedCalls {
            items,
            batch,
            oauth: connector.definition.auth.is_oauth(),
            changes,
        })
    }

    async fn prepare_call(
        &self,
        connector: &Connector,
        credentials: &Credentials,
        access: Access,
        request: &Value,
    ) -> Result<(ResponseSpec, Outgoing), String> {
        let tool = called_tool(connector, request)
            .filter(|tool| access == Access::Host || !tool.host_only)
            .ok_or_else(|| "This connector has no such tool.".to_owned())?;
        let given = request.pointer("/params/arguments").unwrap_or(&Value::Null);
        let args = arguments::resolve(tool, given)?;
        let url = build_url(connector, tool, &args)?;
        let (body, content_type) = match &tool.request.body {
            None => (None, None),
            Some(BodySpec::Json(template)) => {
                let filled = template::render_json(template, &args).map_err(|e| format!("{e}."))?;
                let bytes = serde_json::to_vec(&filled)
                    .map_err(|_| "The body could not be built.".to_owned())?;
                (Some(bytes), Some("application/json"))
            }
            Some(BodySpec::Html(template)) => {
                let filled = template::render_html(template, &args).map_err(|e| format!("{e}."))?;
                (Some(filled.into_bytes()), Some("text/html"))
            }
        };
        if access == Access::Agent {
            let surface = format!("connector:{}", connector.definition.id);
            if let Ok(raw_args) = serde_json::to_vec(&args) {
                goat2_host_secrets::scan_outbound_egress(&surface, &tool.name, &raw_args)
                    .map_err(|hold| hold.confirmation_prompt)?;
            }
            goat2_host_secrets::scan_outbound_egress(&surface, &tool.name, url.as_str().as_bytes())
                .map_err(|hold| hold.confirmation_prompt)?;
            if let Some(bytes) = body.as_deref() {
                goat2_host_secrets::scan_outbound_egress(&surface, &tool.name, bytes)
                    .map_err(|hold| hold.confirmation_prompt)?;
            }
        }
        let headers = build_headers(connector, credentials, body.as_deref(), content_type)?;
        let outgoing = self
            .network
            .prepare(tool.request.method.as_reqwest(), url, headers, body)
            .await
            .map_err(|e| e.to_string())?;
        Ok((tool.response.clone(), outgoing))
    }
}

impl PreparedCalls {
    /// Whether one of the calls is not a read.
    pub fn changes_something(&self) -> bool {
        self.changes
    }

    /// Sends the calls one after the other, each at most once.
    pub async fn dispatch(self) -> Exchange {
        let mut answers = Vec::with_capacity(self.items.len());
        let mut sent_before = false;
        for item in self.items {
            answers.push(match item {
                Item::Ready(answer) => answer,
                Item::Call {
                    id,
                    response,
                    outgoing,
                } => {
                    let outcome = outgoing.send().await;
                    let expired =
                        self.oauth && matches!(&outcome, Ok(answer) if answer.status == 401);
                    // Only while nothing was done yet may the gateway renew the sign-in and ask again.
                    if expired && !sent_before {
                        return Exchange::SignInExpired;
                    }
                    sent_before = true;
                    match read_answer(outcome, &response) {
                        Ok(value) => result(&id, tool_result(&value)),
                        Err(message) => tool_error(&id, &message),
                    }
                }
            });
        }
        if answers.is_empty() {
            Exchange::Accepted
        } else {
            Exchange::Answer(finish(answers, self.batch))
        }
    }
}

impl Connector {
    /// Whether a JSON-RPC request or batch calls a tool that is not a read.
    pub fn changes_something(&self, payload: &Value) -> bool {
        let changes =
            |r: &Value| called_tool(self, r).is_some_and(|tool| tool.effect != ToolEffect::Read);
        payload
            .as_array()
            .map_or_else(|| changes(payload), |items| items.iter().any(changes))
    }
}

fn called_tool<'a>(connector: &'a Connector, request: &Value) -> Option<&'a ToolDefinition> {
    if request.get("method").and_then(Value::as_str) != Some("tools/call") {
        return None;
    }
    let name = request.pointer("/params/name").and_then(Value::as_str)?;
    connector
        .definition
        .tools
        .iter()
        .find(|tool| tool.name == name)
}

fn finish(mut answers: Vec<Value>, batch: bool) -> Value {
    if batch {
        Value::Array(answers)
    } else {
        answers.pop().unwrap_or(Value::Null)
    }
}

fn result(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn tool_error(id: &Value, message: &str) -> Value {
    result(
        id,
        json!({ "content": [{ "type": "text", "text": message }], "isError": true }),
    )
}

fn tool_result(value: &Value) -> Value {
    let text = match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let mut out = json!({ "content": [{ "type": "text", "text": text }], "isError": false });
    if value.is_object() {
        out["structuredContent"] = value.clone();
    }
    out
}

fn initialize(connector: &Connector, request: &Value) -> Value {
    let asked = request
        .pointer("/params/protocolVersion")
        .and_then(Value::as_str)
        .and_then(|v| PROTOCOL_VERSIONS.iter().find(|known| **known == v));
    json!({
        "protocolVersion": asked.unwrap_or(&PROTOCOL_VERSIONS[0]),
        "capabilities": { "tools": {} },
        "serverInfo": {
            "name": connector.definition.id,
            "title": connector.definition.display_name,
            "version": connector.definition.version,
        },
    })
}

fn list_tools(connector: &Connector) -> Value {
    let tools: Vec<Value> = connector
        .definition
        .tools
        .iter()
        .filter(|tool| !tool.host_only)
        .map(ToolDefinition::listing)
        .collect();
    json!({ "tools": tools })
}

fn build_url(
    connector: &Connector,
    tool: &ToolDefinition,
    args: &Arguments,
) -> Result<url::Url, String> {
    let request = &tool.request;
    let path = match &request.alternate_path {
        Some(alternate) if args.contains_key(&alternate.when) => &alternate.path,
        _ => &request.path,
    };
    let multi_segment = tool
        .input
        .iter()
        .filter(|(_, input)| input.format == Some(InputFormat::Path))
        .map(|(name, _)| name.clone())
        .collect();
    let path = template::render_path(path, args, &multi_segment).map_err(|e| format!("{e}."))?;
    let base = connector.definition.base_url.as_str();
    let joined = if path.is_empty() {
        base.to_owned()
    } else {
        format!("{}{path}", base.trim_end_matches('/'))
    };
    let invalid = || "The address could not be built.".to_owned();
    let mut url = url::Url::parse(&joined).map_err(|_| invalid())?;
    // The arguments may only ever add below the base URL.
    let base = url::Url::parse(base).map_err(|_| invalid())?;
    let below = url.path().starts_with(base.path().trim_end_matches('/'));
    if url.origin() != base.origin()
        || !below
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid());
    }
    let mut query = Vec::new();
    for (key, value) in &request.query {
        if let Some(value) = template::render_query(value, args).map_err(|e| format!("{e}."))? {
            query.push(format!(
                "{}={}",
                template::percent_encode(key),
                template::percent_encode(&value)
            ));
        }
    }
    if let Some(Value::Object(extra)) = request.query_from.as_ref().and_then(|name| args.get(name))
    {
        // By name, so one call is one address: a JSON object keeps the caller's order when serde_json's
        // `preserve_order` is on, as it is in a whole-workspace build.
        let mut extra: Vec<_> = extra.iter().collect();
        extra.sort_unstable_by_key(|(key, _)| *key);
        for (key, value) in extra {
            if super::validate::is_request_override(key) {
                return Err(format!(
                    "The query parameter '{key}' can turn a read into a change, so it is not sent."
                ));
            }
            let value = match value {
                Value::String(text) => text.clone(),
                Value::Number(_) | Value::Bool(_) => value.to_string(),
                _ => {
                    return Err(format!(
                        "The query parameter '{key}' must be text, a number, true or false."
                    ));
                }
            };
            query.push(format!(
                "{}={}",
                template::percent_encode(key),
                template::percent_encode(&value)
            ));
        }
    }
    if !query.is_empty() {
        url.set_query(Some(&query.join("&")));
    }
    Ok(url)
}

fn build_headers(
    connector: &Connector,
    credentials: &Credentials,
    body: Option<&[u8]>,
    content_type: Option<&'static str>,
) -> Result<HeaderMap, String> {
    let definition = &connector.definition;
    let mut headers = HeaderMap::new();
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("application/json, text/*;q=0.5, */*;q=0.1"),
    );
    for (name, value) in &definition.headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| "A header is not valid.".to_owned())?;
        let value =
            HeaderValue::from_str(value).map_err(|_| "A header is not valid.".to_owned())?;
        headers.insert(name, value);
    }
    if let Some(content_type) = content_type {
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    }
    let secret = |slot: &str| {
        credentials
            .secret
            .as_ref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                format!(
                    "Add the secret '{slot}' for '{}' in Settings first.",
                    definition.display_name
                )
            })
    };
    let mut add = |name: HeaderName, value: Zeroizing<String>| {
        let mut value = HeaderValue::from_str(&value)
            .map_err(|_| "The saved secret has characters a header cannot hold.".to_owned())?;
        value.set_sensitive(true);
        headers.insert(name, value);
        Ok::<(), String>(())
    };
    match &definition.auth {
        AuthSpec::None {} => {}
        AuthSpec::Bearer { secret: slot } => {
            add(
                AUTHORIZATION,
                Zeroizing::new(format!("Bearer {}", secret(slot)?.trim())),
            )?;
        }
        AuthSpec::Header {
            header,
            secret: slot,
        } => {
            let name = HeaderName::from_bytes(header.as_bytes())
                .map_err(|_| "A header is not valid.".to_owned())?;
            add(name, Zeroizing::new(secret(slot)?.trim().to_owned()))?;
        }
        AuthSpec::Basic {
            username,
            secret: slot,
        } => {
            let pair = Zeroizing::new(format!("{username}:{}", secret(slot)?.trim()));
            let encoded = base64::engine::general_purpose::STANDARD.encode(pair.as_bytes());
            add(AUTHORIZATION, Zeroizing::new(format!("Basic {encoded}")))?;
        }
        AuthSpec::Hmac { secret: slot } => {
            let key = WebhookSecret::new(secret(slot)?.trim().as_bytes())
                .map_err(|_| "The signing secret is empty.".to_owned())?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| "The clock of this computer is wrong.".to_owned())?
                .as_secs();
            let signature = sign_payload(&key, now, body.unwrap_or_default());
            add(
                HeaderName::from_static(TIMESTAMP_HEADER),
                Zeroizing::new(now.to_string()),
            )?;
            add(
                HeaderName::from_static(SIGNATURE_HEADER),
                Zeroizing::new(signature),
            )?;
        }
        AuthSpec::Microsoft { .. } => {
            let token = credentials.access_token.as_ref().ok_or_else(|| {
                format!(
                    "Sign in to '{}' in Settings first.",
                    definition.display_name
                )
            })?;
            add(
                AUTHORIZATION,
                Zeroizing::new(format!("Bearer {}", token.as_str())),
            )?;
        }
    }
    Ok(headers)
}

fn read_answer(outcome: Result<Answer, NetError>, spec: &ResponseSpec) -> Result<Value, String> {
    let answer = outcome.map_err(|e| {
        // The request may have arrived: say so instead of inviting a second one.
        match e {
            NetError::TimedOut | NetError::Unreachable | NetError::ResponseTooLarge => {
                format!("{e} It may still have been carried out, so check before trying again.")
            }
            _ => e.to_string(),
        }
    })?;
    let status = answer.status;
    if (300..400).contains(&status) {
        return Err(format!(
            "The service answered with a redirect (HTTP {status}). GOAT does not follow redirects."
        ));
    }
    if !(200..300).contains(&status) {
        let detail = excerpt(&answer);
        return Err(match status {
            401 | 403 => format!("The service refused the access (HTTP {status}).{detail}"),
            _ => format!("The service answered with HTTP {status}.{detail}"),
        });
    }
    if answer.body.is_empty() {
        return Ok(json!({ "status": status }));
    }
    match serde_json::from_slice::<Value>(&answer.body) {
        Ok(value) => shape(&value, spec),
        Err(_) if !spec.is_empty() => Err("The service did not answer with JSON.".to_owned()),
        Err(_) if answer.content_type.starts_with("text/") => Ok(Value::String(
            String::from_utf8_lossy(&answer.body).into_owned(),
        )),
        Err(_) => Err(format!(
            "The service answered with {} bytes that are not text.",
            answer.body.len()
        )),
    }
}

fn excerpt(answer: &Answer) -> String {
    let text = String::from_utf8_lossy(&answer.body);
    let text = goat2_secret_redaction::redact_text(text.trim());
    if text.is_empty() || answer.content_type.starts_with("text/html") {
        return String::new();
    }
    format!(
        " {}",
        text.chars()
            .take(MAX_ERROR_EXCERPT_CHARS)
            .collect::<String>()
    )
}

/// Applies the response mapping.
fn shape(value: &Value, spec: &ResponseSpec) -> Result<Value, String> {
    let Some(items) = &spec.items else {
        return if spec.fields.is_empty() {
            Ok(match value {
                Value::Array(_) => json!({ "items": value }),
                other => other.clone(),
            })
        } else {
            pick_fields(value, spec)
        };
    };
    let path = JsonPath::parse(items).map_err(|e| e.to_string())?;
    let entries = path.select(value).map_err(|e| e.to_string())?;
    let shaped: Result<Vec<Value>, String> = entries
        .into_iter()
        .map(|entry| {
            if spec.fields.is_empty() {
                Ok(entry.clone())
            } else {
                pick_fields(entry, spec)
            }
        })
        .collect();
    Ok(json!({ "items": shaped? }))
}

fn pick_fields(value: &Value, spec: &ResponseSpec) -> Result<Value, String> {
    let mut out = Map::new();
    for (name, path) in &spec.fields {
        let path = JsonPath::parse(path).map_err(|e| e.to_string())?;
        let found = path.select(value).map_err(|e| e.to_string())?;
        if path.has_wildcard() {
            out.insert(
                name.clone(),
                Value::Array(found.into_iter().cloned().collect()),
            );
        } else if let Some(first) = found.first() {
            out.insert(name.clone(), (*first).clone());
        }
    }
    Ok(Value::Object(out))
}

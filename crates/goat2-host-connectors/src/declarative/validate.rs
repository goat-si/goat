//! The rules a `connector.json` must pass, sorted by the import gate that reports them.
//!
//! The host's approval policy reads tool names. It never sees the request behind a name, so the rules here make the two
//! agree: a definition whose name hides what its request does is refused.

use std::collections::BTreeSet;

use goat2_host_gateway::gateway::outbound_webhooks::NetGuard;
use serde_json::Value;

use super::jsonpath::JsonPath;
use super::manifest::{
    AuthSpec, BodySpec, ConnectorDefinition, HttpMethod, InputFormat, InputSpec, InputType,
    SCHEMA_VERSION, ToolDefinition, ToolEffect,
};
use super::template::{self, Segment};
use super::{Gate, Refusal};
use crate::policy::{
    ExternalSendClassification, ExternalSendLabeler, TARGET_ARGUMENT_NAMES, normalized_host,
};

pub const MAX_TOOLS: usize = 64;
pub const MAX_INPUTS: usize = 32;
pub const MAX_DESCRIPTION_CHARS: usize = 1_000;
/// The base URL of Microsoft Graph, the only one a Microsoft sign-in may be used with.
pub const MICROSOFT_GRAPH_URL: &str = "https://graph.microsoft.com/v1.0";

/// Who wrote a definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Author<'a> {
    /// Compiled into GOAT with a fixed address, for this catalog preset.
    BuiltIn { preset: &'a str },
    /// A person's own: an imported package, or a template with their address.
    Person,
}

impl Author<'_> {
    fn preset(&self) -> Option<&str> {
        match self {
            Self::BuiltIn { preset } => Some(preset),
            Self::Person => None,
        }
    }
}

/// Hosts that a built-in connector or channel covers with rules of its own (approved mail drafts, no permanent
/// deletion, access records). Reaching them through a generic definition would go around those rules.
const DEDICATED_HOSTS: [&str; 15] = [
    "googleapis.com",
    "google.com",
    "graph.microsoft.com",
    "graph.microsoft.us",
    "dod-graph.microsoft.us",
    "microsoftgraph.chinacloudapi.cn",
    "outlook.com",
    "outlook.office.com",
    "outlook.office365.com",
    "svc.cloud.microsoft",
    "login.microsoftonline.com",
    "slack.com",
    "discord.com",
    "discordapp.com",
    "api.telegram.org",
];

/// Whether `host` belongs to a connector or channel GOAT already has.
pub fn has_dedicated_connector(host: &str) -> bool {
    let host = normalized_host(host);
    let within = |known: &str| {
        host == known
            || host
                .strip_suffix(known)
                .is_some_and(|prefix| prefix.ends_with('.'))
    };
    DEDICATED_HOSTS.iter().any(|known| within(known))
        || crate::catalog::starter_catalog()
            .iter()
            .filter_map(|entry| entry.default_url.as_deref())
            .filter_map(|url| url::Url::parse(url).ok())
            .any(|url| url.host_str().is_some_and(|h| within(&normalized_host(h))))
}

fn refuse(gate: Gate, code: &'static str, message: impl Into<String>) -> Refusal {
    Refusal::new(gate, code, message)
}

fn schema(code: &'static str, message: impl Into<String>) -> Refusal {
    refuse(Gate::Manifest, code, message)
}

/// Every rule in gate order, except the identity rules that need the installed connectors.
pub fn validate(
    definition: &ConnectorDefinition,
    author: Author<'_>,
    guard: &NetGuard,
) -> Result<(), Refusal> {
    validate_manifest(definition, author)?;
    validate_endpoint(definition, author, guard)?;
    validate_secrets(definition)
}

fn is_text(value: &str, max_chars: usize) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= max_chars
        && !value.chars().any(|c| c.is_control() && c != '\n')
        // Direction overrides can make a reviewed text read differently from what it says.
        && !value.chars().any(|c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

/// Gate 3: the shape of the definition and its tools.
pub fn validate_manifest(
    definition: &ConnectorDefinition,
    author: Author<'_>,
) -> Result<(), Refusal> {
    if definition.schema_version != SCHEMA_VERSION {
        return Err(schema(
            "unsupported_schema_version",
            format!("schemaVersion must be {SCHEMA_VERSION}."),
        ));
    }
    if !goat2_contracts::is_valid_connector_id(&definition.id) {
        return Err(schema(
            "invalid_id",
            "id must use a-z, 0-9 and '-', at most 40 characters.",
        ));
    }
    if !is_text(&definition.display_name, 80) || definition.display_name.contains('\n') {
        return Err(schema(
            "invalid_display_name",
            "displayName must be 1 to 80 characters on one line.",
        ));
    }
    let version_ok = (1..=32).contains(&definition.version.len())
        && definition
            .version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'));
    if !version_ok {
        return Err(schema(
            "invalid_version",
            "version must be 1 to 32 characters such as 1.0.0.",
        ));
    }
    if !definition.description.is_empty()
        && !is_text(&definition.description, MAX_DESCRIPTION_CHARS)
    {
        return Err(schema(
            "invalid_description",
            "description is too long or has control characters.",
        ));
    }
    if let AuthSpec::Microsoft { tenant, scopes } = &definition.auth {
        if author == Author::Person {
            return Err(schema(
                "auth_not_allowed",
                "Microsoft sign-in is only for GOAT's own connectors.",
            ));
        }
        if !is_entra_tenant(tenant) || scopes.is_empty() {
            return Err(schema(
                "invalid_auth",
                "The Microsoft tenant or scopes are not valid.",
            ));
        }
    }
    if let AuthSpec::Basic { username, .. } = &definition.auth
        && (!is_text(username, 128) || username.contains([':', '\n']))
    {
        return Err(schema("invalid_auth", "The Basic user name is not valid."));
    }
    for (name, value) in &definition.headers {
        check_header(name, Some(value))?;
    }
    if let AuthSpec::Header { header, .. } = &definition.auth {
        check_header(header, None)?;
    }
    if definition.tools.is_empty() || definition.tools.len() > MAX_TOOLS {
        return Err(schema(
            "invalid_tool_count",
            format!("A connector needs 1 to {MAX_TOOLS} tools."),
        ));
    }
    let mut names = BTreeSet::new();
    for tool in &definition.tools {
        if !names.insert(tool.name.as_str()) {
            return Err(schema(
                "duplicate_tool",
                format!("The tool '{}' is defined twice.", tool.name),
            ));
        }
        validate_tool(definition, tool, author)?;
    }
    Ok(())
}

/// `common`, `organizations`, `consumers` or a tenant ID.
pub fn is_entra_tenant(tenant: &str) -> bool {
    matches!(tenant, "common" | "organizations" | "consumers")
        || (tenant.len() == 36 && uuid::Uuid::try_parse(tenant).is_ok())
}

/// Names servers read as "treat this request as another method or address". A GET with one of them is no longer a read,
/// so they are refused in headers, query parameters and bodies. Servers differ in how they spell a name, so only its
/// letters and digits count.
pub(super) fn is_request_override(name: &str) -> bool {
    let plain: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    ["methodoverride", "httpmethod", "overridemethod"]
        .iter()
        .any(|word| plain.contains(word))
        || matches!(
            plain.as_str(),
            "xmethod" | "xoriginalurl" | "xoriginaluri" | "xoriginalmethod" | "xrewriteurl"
        )
        // "_method" and what a server turns into it, but not a parameter that is simply called "method".
        || (plain == "method" && !name.eq_ignore_ascii_case("method"))
}

/// The first key anywhere in a JSON body that [is_request_override] refuses.
fn override_key(value: &Value) -> Option<&str> {
    match value {
        Value::Array(items) => items.iter().find_map(override_key),
        Value::Object(map) => map.iter().find_map(|(key, value)| {
            // "httpMethod" is an ordinary field, of a monitor for example.
            let ordinary = key.to_ascii_lowercase().replace('_', "") == "httpmethod";
            (is_request_override(key) && !ordinary)
                .then_some(key.as_str())
                .or_else(|| override_key(value))
        }),
        _ => None,
    }
}

fn check_header(name: &str, value: Option<&str>) -> Result<(), Refusal> {
    let lower = name.to_ascii_lowercase();
    let token = (1..=64).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    // These change where a request goes, how it is framed, or what the receiver believes about it.
    let reserved = matches!(
        lower.as_str(),
        "host"
            | "content-length"
            | "content-type"
            | "transfer-encoding"
            | "connection"
            | "upgrade"
            | "te"
            | "trailer"
            | "expect"
            | "forwarded"
            | "cookie"
            | "proxy-authorization"
    ) || ["x-goat-", "x-forwarded-", "proxy-"]
        .iter()
        .any(|p| lower.starts_with(p));
    if !token || reserved || is_request_override(name) {
        return Err(schema(
            "header_not_allowed",
            format!("The header '{name}' cannot be set."),
        ));
    }
    if let Some(value) = value
        && (value.len() > 512 || !value.bytes().all(|b| (0x20..0x7f).contains(&b)))
    {
        return Err(schema(
            "invalid_header",
            format!("The value of the header '{name}' is not valid."),
        ));
    }
    Ok(())
}

fn validate_tool(
    definition: &ConnectorDefinition,
    tool: &ToolDefinition,
    author: Author<'_>,
) -> Result<(), Refusal> {
    let at = |code, message: String| Err(schema(code, format!("Tool '{}': {message}", tool.name)));
    let name_ok = (1..=64).contains(&tool.name.len())
        && tool
            .name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase())
        && tool
            .name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if !name_ok {
        return at(
            "invalid_tool_name",
            "the name must use a-z, 0-9 and '_'.".to_owned(),
        );
    }
    if !is_text(&tool.description, MAX_DESCRIPTION_CHARS) {
        return at(
            "invalid_description",
            "a description of at most 1000 characters is needed.".to_owned(),
        );
    }
    if tool.host_only && author == Author::Person {
        return at(
            "host_only_not_allowed",
            "hostOnly is only for GOAT's own connectors.".to_owned(),
        );
    }
    validate_effect(definition, tool, author)?;
    if tool.input.len() > MAX_INPUTS {
        return at("too_many_inputs", format!("at most {MAX_INPUTS} inputs."));
    }
    for (name, input) in &tool.input {
        validate_input(tool, name, input)?;
    }
    validate_target(tool)?;
    validate_request(tool)?;
    validate_response(tool)
}

fn validate_effect(
    definition: &ConnectorDefinition,
    tool: &ToolDefinition,
    author: Author<'_>,
) -> Result<(), Refusal> {
    let at = |message: &str| {
        Err(schema(
            "effect_mismatch",
            format!("Tool '{}': {message}", tool.name),
        ))
    };
    let class = ExternalSendLabeler::classify_with_context(
        &definition.id,
        Some(&definition.base_url),
        author.preset(),
        &tool.name,
    );
    let reads_by_name = ExternalSendLabeler::is_host_verified_readonly_name(&tool.name);
    let get = tool.request.method == HttpMethod::Get;
    if class == ExternalSendClassification::PermanentEmailDeletion {
        return at("permanently deleting mail is not allowed.");
    }
    if (class == ExternalSendClassification::GmailDraftToSend)
        != (tool.effect == ToolEffect::EmailDraftSend)
        || (tool.effect == ToolEffect::EmailDraftSend && author == Author::Person)
    {
        return at("sending mail is only possible through GOAT's own mail connectors.");
    }
    if !get && reads_by_name {
        return at(
            "the name says it reads, but the request can change something. Use a name such as create_ or update_.",
        );
    }
    match tool.effect {
        ToolEffect::Read if !(get && reads_by_name) => {
            return at("'read' needs GET and a name such as list_, get_ or search_.");
        }
        ToolEffect::ExternalSend
            if !matches!(
                class,
                ExternalSendClassification::ExternalMessageOrInvite
                    | ExternalSendClassification::CreditSpendConfirmation
                    | ExternalSendClassification::HighRiskOneShot
            ) =>
        {
            return at(
                "'external_send' needs a name that says so, such as send_message or publish_.",
            );
        }
        _ => {}
    }
    if class == ExternalSendClassification::ExternalMessageOrInvite
        && tool.effect != ToolEffect::ExternalSend
    {
        return at("the name says it reaches other people, so its effect must be 'external_send'.");
    }
    if matches!(
        class,
        ExternalSendClassification::HighRiskOneShot
            | ExternalSendClassification::CreditSpendConfirmation
    ) && !matches!(
        tool.effect,
        ToolEffect::ExternalSend | ToolEffect::Destructive
    ) {
        return at(
            "the name says it is high risk, so its effect must be 'external_send' or 'destructive'.",
        );
    }
    if tool.request.method == HttpMethod::Delete && tool.effect != ToolEffect::Destructive {
        return at("DELETE needs the effect 'destructive'.");
    }
    Ok(())
}

fn validate_input(tool: &ToolDefinition, name: &str, input: &InputSpec) -> Result<(), Refusal> {
    let at = |message: &str| {
        Err(schema(
            "invalid_input",
            format!("Tool '{}', input '{name}': {message}", tool.name),
        ))
    };
    if !template::is_input_name(name) || name == template::EACH_ITEM {
        return at("the name is not valid.");
    }
    if !input.description.is_empty() && !is_text(&input.description, MAX_DESCRIPTION_CHARS) {
        return at("the description is not valid.");
    }
    if (input.format.is_some() || !input.choices.is_empty()) && input.kind != InputType::String {
        return at("only a string can have a format or an enum.");
    }
    if input.choices.len() > 64 || input.choices.iter().any(|c| !is_text(c, 128)) {
        return at("the enum is not valid.");
    }
    if input.format == Some(InputFormat::Path) && tool.request.method != HttpMethod::Get {
        return at(
            "a free path is only possible with GET. Give each request that changes something a fixed path.",
        );
    }
    if let Some(default) = &input.default {
        if input.required {
            return at("a required input cannot have a default.");
        }
        if super::arguments::check_value(name, input, default).is_err() {
            return at("the default does not fit the input.");
        }
    }
    Ok(())
}

/// The approval policy finds the recipient of a call by argument name. Only the declared target may use such a name,
/// so no second argument can stand in for the one the request really uses.
fn validate_target(tool: &ToolDefinition) -> Result<(), Refusal> {
    let at = |message: String| {
        Err(schema(
            "invalid_target",
            format!("Tool '{}': {message}", tool.name),
        ))
    };
    let reads_as_target = |except: Option<&str>| {
        TARGET_ARGUMENT_NAMES
            .iter()
            .find(|n| tool.input.contains_key(**n) && Some(**n) != except)
    };
    match (tool.effect == ToolEffect::ExternalSend, &tool.target) {
        // Without a target every call is approved on its own.
        (true, None) => {
            if let Some(name) = reads_as_target(None) {
                return at(format!(
                    "'{name}' reads as the recipient, so it must be the target."
                ));
            }
        }
        (false, Some(_)) => return at("only 'external_send' has a target.".to_owned()),
        (true, Some(target)) => {
            let fits = tool
                .input
                .get(target)
                .is_some_and(|i| i.required && i.kind == InputType::String);
            if !fits {
                return at("the target must be a required string input.".to_owned());
            }
            if let Some(other) = reads_as_target(Some(target)) {
                return at(format!(
                    "'{other}' reads as the recipient, but the target is '{target}'."
                ));
            }
        }
        (false, None) => {}
    }
    Ok(())
}

fn is_path_text(text: &str) -> bool {
    text.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'/' | b'-'
                    | b'.'
                    | b'_'
                    | b'~'
                    | b':'
                    | b'@'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
            )
    })
}

fn validate_request(tool: &ToolDefinition) -> Result<(), Refusal> {
    let at = |code, message: String| schema(code, format!("Tool '{}': {message}", tool.name));
    let bad_template = |e: template::TemplateError| at("invalid_template", format!("{e}."));
    let request = &tool.request;
    let mut used = BTreeSet::new();
    let known = |name: &str| {
        tool.input
            .get(name)
            .ok_or_else(|| at("unknown_input", format!("'{name}' is not an input.")))
    };
    let mut check_path = |path: &str, when: Option<&str>| -> Result<(), Refusal> {
        if path.len() > 512 || !(path.is_empty() || path.starts_with('/')) || path.starts_with("//")
        {
            return Err(at(
                "invalid_path",
                "a path is empty or starts with one '/'.".to_owned(),
            ));
        }
        for segment in template::parse(path).map_err(bad_template)? {
            match segment {
                Segment::Text(text) if !is_path_text(text) => {
                    return Err(at(
                        "invalid_path",
                        "a path cannot contain '%', '?', '#' or spaces.".to_owned(),
                    ));
                }
                Segment::Text(_) => {}
                Segment::Input(name) => {
                    let input = known(name)?;
                    let scalar = !matches!(input.kind, InputType::StringList | InputType::Object);
                    if !scalar || !(input.always_present() || when == Some(name)) {
                        return Err(at(
                            "invalid_path",
                            format!("'{name}' in a path must be a required simple value."),
                        ));
                    }
                    used.insert(name.to_owned());
                }
            }
        }
        // The literal part alone must already be a safe path.
        if path.split('/').any(|part| matches!(part, "." | "..")) {
            return Err(at(
                "invalid_path",
                "a path cannot contain '.' or '..'.".to_owned(),
            ));
        }
        Ok(())
    };
    check_path(&request.path, None)?;
    if let Some(alternate) = &request.alternate_path {
        let input = known(&alternate.when)?;
        if input.always_present() {
            return Err(at(
                "invalid_path",
                "alternatePath depends on an optional input without a default.".to_owned(),
            ));
        }
        check_path(&alternate.path, Some(&alternate.when))?;
        if !template::parse(&alternate.path)
            .map_err(bad_template)?
            .contains(&Segment::Input(&alternate.when))
        {
            return Err(at(
                "invalid_path",
                "alternatePath must use the input it depends on.".to_owned(),
            ));
        }
    }
    if request.query.len() > 32 {
        return Err(at(
            "invalid_query",
            "at most 32 query parameters.".to_owned(),
        ));
    }
    for (key, value) in &request.query {
        if key.is_empty()
            || key.len() > 64
            || !key.bytes().all(|b| (0x21..0x7f).contains(&b))
            || key.contains("{{")
        {
            return Err(at(
                "invalid_query",
                format!("the query parameter '{key}' is not valid."),
            ));
        }
        if is_request_override(key) {
            return Err(at(
                "request_override",
                format!("'{key}' can turn the request into another one."),
            ));
        }
        if goat2_secret_redaction::is_secret_name(key) {
            return Err(at(
                "credential_in_query",
                format!("'{key}' would put a credential in the address."),
            ));
        }
        let whole = template::whole_input(value).is_some();
        for segment in template::parse(value).map_err(bad_template)? {
            if let Segment::Input(name) = segment {
                let input = known(name)?;
                let scalar = !matches!(input.kind, InputType::StringList | InputType::Object);
                if !scalar || !(whole || input.always_present()) {
                    return Err(at(
                        "invalid_query",
                        format!("'{name}' does not fit the query."),
                    ));
                }
                used.insert(name.to_owned());
            }
        }
    }
    if let Some(name) = &request.query_from {
        if request.method != HttpMethod::Get || known(name)?.kind != InputType::Object {
            return Err(at(
                "invalid_query",
                "queryFrom needs GET and an object input.".to_owned(),
            ));
        }
        used.insert(name.clone());
    }
    match &request.body {
        Some(_) if request.method == HttpMethod::Get => {
            return Err(at("invalid_body", "GET has no body.".to_owned()));
        }
        Some(BodySpec::Json(body)) => {
            if let Some(key) = override_key(body) {
                return Err(at(
                    "request_override",
                    format!("'{key}' can turn the request into another one."),
                ));
            }
            let inputs = template::body_inputs(body).map_err(bad_template)?;
            for name in &inputs.whole {
                known(name)?;
            }
            for name in &inputs.embedded {
                let input = known(name)?;
                if matches!(input.kind, InputType::StringList | InputType::Object)
                    || !input.always_present()
                {
                    return Err(at(
                        "invalid_body",
                        format!("'{name}' inside a text must be a required simple value."),
                    ));
                }
            }
            for name in &inputs.each {
                if known(name)?.kind != InputType::StringList {
                    return Err(at(
                        "invalid_body",
                        format!("'$each' needs a string_list, and '{name}' is none."),
                    ));
                }
            }
            used.extend(inputs.whole);
            used.extend(inputs.embedded);
            used.extend(inputs.each);
        }
        Some(BodySpec::Html(html)) => {
            if html.len() > 16 * 1024 {
                return Err(at("invalid_body", "the HTML body is too long.".to_owned()));
            }
            for segment in template::parse(html).map_err(bad_template)? {
                if let Segment::Input(name) = segment {
                    let input = known(name)?;
                    if matches!(input.kind, InputType::StringList | InputType::Object)
                        || !input.always_present()
                    {
                        return Err(at(
                            "invalid_body",
                            format!("'{name}' inside HTML must be a required simple value."),
                        ));
                    }
                    used.insert(name.to_owned());
                }
            }
        }
        None => {}
    }
    if let Some(unused) = tool.input.keys().find(|name| !used.contains(*name)) {
        return Err(at(
            "unused_input",
            format!("'{unused}' is never sent, so a call could claim something it does not do."),
        ));
    }
    Ok(())
}

fn validate_response(tool: &ToolDefinition) -> Result<(), Refusal> {
    let at = |message: String| {
        schema(
            "invalid_response",
            format!("Tool '{}': {message}", tool.name),
        )
    };
    if let Some(items) = &tool.response.items {
        JsonPath::parse(items).map_err(|e| at(format!("items: {e}.")))?;
    }
    if tool.response.fields.len() > 64 {
        return Err(at("at most 64 fields.".to_owned()));
    }
    for (name, path) in &tool.response.fields {
        if !template::is_input_name(name) {
            return Err(at(format!("the field name '{name}' is not valid.")));
        }
        JsonPath::parse(path).map_err(|e| at(format!("{name}: {e}.")))?;
    }
    Ok(())
}

/// Gate 5, the part that needs no DNS.
pub fn validate_endpoint(
    definition: &ConnectorDefinition,
    author: Author<'_>,
    guard: &NetGuard,
) -> Result<(), Refusal> {
    let refuse = |code, message: &str| Err(refuse(Gate::Endpoint, code, message));
    let raw = definition.base_url.as_str();
    if raw.contains(['?', '#', '\\', '%']) {
        return refuse(
            "invalid_url",
            "baseUrl cannot have a query, a fragment or encoded characters.",
        );
    }
    let url = match guard.validate_url(raw) {
        Ok(url) => url,
        Err(e) => {
            return refuse(
                e.code(),
                "baseUrl must be a public https address without credentials.",
            );
        }
    };
    if !is_path_text(url.path()) || url.path().split('/').any(|part| matches!(part, "." | "..")) {
        return refuse("invalid_url", "The path of baseUrl is not valid.");
    }
    if definition.auth.is_oauth() && raw != MICROSOFT_GRAPH_URL {
        return refuse(
            "wrong_sign_in_host",
            "A Microsoft sign-in is only used with Microsoft Graph.",
        );
    }
    if author == Author::Person && url.host_str().is_some_and(has_dedicated_connector) {
        return refuse(
            "dedicated_connector_exists",
            "GOAT has its own connector for this service, with rules a package would go around. Use that one.",
        );
    }
    Ok(())
}

/// Gate 6: secrets are named, never contained.
pub fn validate_secrets(definition: &ConnectorDefinition) -> Result<(), Refusal> {
    let refuse = |code, message: String| Err(refuse(Gate::Secrets, code, message));
    let mut names = BTreeSet::new();
    for slot in &definition.secrets {
        let plain = (1..=32).contains(&slot.name.len())
            && slot
                .name
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_lowercase())
            && slot
                .name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        // The OAuth client slots belong to the sign-in code.
        if !plain || slot.name.starts_with("oauth_") || !names.insert(slot.name.as_str()) {
            return refuse(
                "invalid_secret_slot",
                format!("The secret slot '{}' is not valid.", slot.name),
            );
        }
        if !is_text(&slot.label, 80) {
            return refuse(
                "invalid_secret_slot",
                format!("The secret slot '{}' needs a label.", slot.name),
            );
        }
    }
    let used = definition.auth.secret();
    if let Some(name) = used
        && !names.contains(name)
    {
        return refuse(
            "undeclared_secret",
            format!("auth uses the secret '{name}', which is not declared."),
        );
    }
    if let Some(unused) = names.iter().find(|name| Some(**name) != used) {
        return refuse(
            "unused_secret",
            format!("The secret '{unused}' is declared but never used."),
        );
    }
    if let Some(name) = definition.headers.keys().find(|n| {
        n.eq_ignore_ascii_case("authorization") || goat2_secret_redaction::is_secret_name(n)
    }) {
        return refuse(
            "credential_header",
            format!("'{name}' is a credential. Describe it in auth."),
        );
    }
    let value = serde_json::to_value(definition).unwrap_or(Value::Null);
    if value.is_null() || holds_secret(&value) {
        return refuse(
            "embedded_secret",
            "The definition contains something that looks like a secret. Declare a secret slot instead.".to_owned(),
        );
    }
    Ok(())
}

fn holds_secret(value: &Value) -> bool {
    match value {
        Value::String(text) => is_secret_text(text),
        Value::Array(items) => items.iter().any(holds_secret),
        Value::Object(map) => map
            .iter()
            .any(|(k, v)| is_secret_text(k) || holds_secret(v)),
        _ => false,
    }
}

/// Whether the redaction rules, or a secret this machine holds right now, match `text`.
pub(super) fn is_secret_text(text: &str) -> bool {
    goat2_secret_redaction::redact_text(text) != text
}

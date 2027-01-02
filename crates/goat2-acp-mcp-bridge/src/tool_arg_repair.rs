//! Safe trailing-garbage JSON repair and stray nested routing wrapper-key stripping for
//! LLM-emitted MCP tool arguments.
//!
//! Guarantees fail-closed semantics:
//! - Lexes balanced `{...}` object boundaries while respecting JSON strings and escapes.
//! - Rejects duplicate object keys at every nesting depth (including Unicode-escaped duplicates).
//! - Repairs only provably contentless, single-char closing delimiter, or safe tool-description
//!   XML markup tails; refuses any ambiguous parameter tag, second JSON value, or trailing data.
//! - Strips undeclared stray nested routing wrapper keys (`namespace`, `toolName`) with
//!   structured telemetry that never logs raw argument values.

use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};
use std::fmt;

/// Maximum JSON object nesting depth allowed during balanced boundary lexing and wrapper walk.
const MAX_JSON_DEPTH: usize = 128;
/// Maximum number of stray closing delimiters accepted in a composite delimiter+markup tail.
const MAX_STRAY_CLOSERS: usize = 4;

/// Routing wrapper keys LLMs occasionally leak inside MCP tool argument payloads.
pub const ROUTING_WRAPPER_KEYS: [&str; 2] = ["namespace", "toolName"];

/// Non-parameter XML tags that may appear as leaked tool-description markup after a valid `{...}`.
const SAFE_DESCRIPTION_MARKUP_TAGS: &[&str] = &[
    "description",
    "tool_description",
    "usage",
    "hint",
    "instructions",
    "note",
    "notes",
    "summary",
    "doc",
    "docs",
    "example",
    "examples",
];

/// Tag names indicating parameter data or a new tool invocation; any occurrence in the tail
/// forces a fail-closed refusal (parameter tags refuse both open and close; invocation tags
/// refuse any opening tag that could start a second call).
const AMBIGUOUS_PARAMETER_TAGS: &[&str] = &[
    "parameter",
    "parameters",
    "param",
    "params",
    "arg",
    "args",
    "argument",
    "arguments",
    "arg_key",
    "arg_value",
    "input",
    "inputs",
    "field",
    "fields",
    "key",
    "value",
    "entry",
    "item",
];

/// Classification of a repaired trailing-garbage tail after a balanced leading JSON object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SafeTailKind {
    /// One stray closing delimiter character (`}`, `]`, `)`, `,`, `;`).
    SingleCharDelimiter,
    /// Two to four stray closing delimiter characters (`}}`, `}]`, etc.) with no content.
    RepeatedClosingDelimiters,
    /// Pure contentless closing markup tags (`</tool_call>`, `</invoke>`, etc.) or empty tags.
    ContentlessMarkup,
    /// Balanced leaked tool-description XML markup with no nested parameter tags.
    ToolDescriptionMarkup,
    /// Combination of stray closing delimiter(s) and safe closing/description markup.
    DelimiterAndMarkup,
}

impl SafeTailKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SingleCharDelimiter => "single_char_delimiter",
            Self::RepeatedClosingDelimiters => "repeated_closing_delimiters",
            Self::ContentlessMarkup => "contentless_markup",
            Self::ToolDescriptionMarkup => "tool_description_markup",
            Self::DelimiterAndMarkup => "delimiter_and_markup",
        }
    }
}

/// Outcome of parsing (and optionally repairing) raw LLM-emitted tool argument JSON.
#[derive(Debug, Clone, PartialEq)]
pub struct RepairOutcome {
    pub value: Value,
    pub repaired: bool,
    pub tail_kind: Option<SafeTailKind>,
    pub trimmed_tail_bytes: usize,
}

impl RepairOutcome {
    /// Structured telemetry JSON for repaired payloads (never logs raw argument values).
    #[must_use]
    pub fn to_telemetry_json(&self, tool: Option<&str>) -> Value {
        json!({
            "event": "mcp_tool_args_repaired",
            "tool": tool,
            "repaired": self.repaired,
            "tailKind": self.tail_kind.map(SafeTailKind::as_str),
            "trimmedTailBytes": self.trimmed_tail_bytes,
        })
    }
}

/// Fail-closed reason why raw tool argument JSON could not be safely parsed or repaired.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepairError {
    NotAnObject,
    UnbalancedObject,
    MaxDepthExceeded,
    InvalidJson(String),
    DuplicateKey { key: String },
    AmbiguousTail { reason: String },
}

impl RepairError {
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NotAnObject => "not_an_object",
            Self::UnbalancedObject => "unbalanced_object",
            Self::MaxDepthExceeded => "max_depth_exceeded",
            Self::InvalidJson(_) => "invalid_json",
            Self::DuplicateKey { .. } => "duplicate_key",
            Self::AmbiguousTail { .. } => "ambiguous_tail",
        }
    }

    /// JSON-RPC `-32602` error response for a refused call; nothing left the bridge.
    #[must_use]
    pub fn answer(&self, id: Value) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": crate::tool_preflight::INVALID_PARAMS,
                "message": self.to_string(),
                "data": {
                    "reason": self.code(),
                    "nothingSent": true,
                }
            }
        })
    }
}

impl fmt::Display for RepairError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAnObject => {
                f.write_str("tool arguments must begin with a JSON object '{...}'")
            }
            Self::UnbalancedObject => {
                f.write_str("unbalanced JSON object braces in tool arguments")
            }
            Self::MaxDepthExceeded => f.write_str("tool arguments exceed maximum nesting depth"),
            Self::InvalidJson(msg) => write!(
                f,
                "invalid JSON in tool arguments: {}",
                crate::tool_preflight::shown(msg)
            ),
            Self::DuplicateKey { key } => write!(
                f,
                "refused tool arguments with duplicate JSON key '{}'",
                crate::tool_preflight::shown(key)
            ),
            Self::AmbiguousTail { reason } => write!(
                f,
                "refused ambiguous trailing content after JSON object: {}",
                crate::tool_preflight::shown(reason)
            ),
        }
    }
}

impl std::error::Error for RepairError {}

/// Declared property paths of a tool's `inputSchema` used to prevent stripping legitimate fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeclaredKeyPaths {
    /// JSON pointer paths relative to `arguments` (e.g. `"/namespace"`, `"/spec/namespace"`).
    pub paths: BTreeSet<String>,
    /// Pointer prefixes whose subtrees accept arbitrary dynamic keys (e.g. `"/args"` with no
    /// `properties` or composed/dynamic schemas).
    pub opaque_prefixes: BTreeSet<String>,
    /// True when the root schema is opaque (`$ref`/`allOf`/`anyOf`/`oneOf`/`patternProperties`
    /// or truncated at the path/depth cap) so keys cannot be proven undeclared.
    pub opaque: bool,
}

impl DeclaredKeyPaths {
    /// Extracts declared property paths from a JSON Schema object (`inputSchema`).
    #[must_use]
    pub fn from_input_schema(schema: &Value) -> Self {
        let mut out = Self::default();
        collect_schema_paths(schema, "", 0, &mut out);
        out
    }

    #[must_use]
    pub fn allows(&self, pointer: &str) -> bool {
        if self.opaque || self.paths.contains(pointer) {
            return true;
        }
        self.opaque_prefixes.iter().any(|prefix| {
            pointer
                .strip_prefix(prefix.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        })
    }

    /// Approximate byte size of stored paths for bounding [`crate::tool_preflight::ToolIndex`].
    #[must_use]
    pub fn byte_size(&self) -> usize {
        self.paths
            .iter()
            .chain(&self.opaque_prefixes)
            .map(String::len)
            .sum()
    }
}

fn mark_opaque(prefix: &str, out: &mut DeclaredKeyPaths) {
    if prefix.is_empty() {
        out.opaque = true;
    } else if out.opaque_prefixes.len() < 1024 {
        out.opaque_prefixes.insert(prefix.to_owned());
    } else {
        out.opaque = true;
    }
}

fn collect_schema_paths(schema: &Value, prefix: &str, depth: usize, out: &mut DeclaredKeyPaths) {
    if depth >= MAX_JSON_DEPTH || out.paths.len() >= 1024 {
        out.opaque = true;
        return;
    }
    let Some(obj) = schema.as_object() else {
        return;
    };
    let has_composition = [
        "$ref",
        "allOf",
        "anyOf",
        "oneOf",
        "patternProperties",
        "if",
        "then",
        "else",
        "dependentSchemas",
    ]
    .iter()
    .any(|k| obj.contains_key(*k));
    if has_composition {
        mark_opaque(prefix, out);
    }
    let props = obj.get("properties").and_then(Value::as_object);
    let closed = obj.get("additionalProperties") == Some(&json!(false));
    let is_open_object_without_props = props.is_none()
        && !closed
        && (obj.get("type") == Some(&json!("object")) || obj.contains_key("additionalProperties"));
    if is_open_object_without_props {
        mark_opaque(prefix, out);
    }
    if let Some(props) = props {
        for (name, subschema) in props {
            let escaped = escape_pointer_segment(name);
            let ptr = format!("{prefix}/{escaped}");
            if out.paths.len() < 1024 {
                out.paths.insert(ptr.clone());
            } else {
                out.opaque = true;
                return;
            }
            collect_schema_paths(subschema, &ptr, depth + 1, out);
        }
    }
    if let Some(items) = obj.get("items") {
        match items {
            Value::Array(tuple_items) => {
                for (idx, sub) in tuple_items.iter().enumerate() {
                    collect_schema_paths(sub, &format!("{prefix}/{idx}"), depth + 1, out);
                }
            }
            other => collect_schema_paths(other, &format!("{prefix}/*"), depth + 1, out),
        }
    }
    if let Some(prefix_items) = obj.get("prefixItems").and_then(Value::as_array) {
        for (idx, sub) in prefix_items.iter().enumerate() {
            collect_schema_paths(sub, &format!("{prefix}/{idx}"), depth + 1, out);
        }
    }
}

fn escape_pointer_segment(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

/// One stray routing wrapper key removed from tool arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrippedWrapperKey {
    pub pointer: String,
    pub key: String,
}

/// Structured telemetry describing stripped routing wrapper keys.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WrapperStripTelemetry {
    pub tool: Option<String>,
    pub stripped: Vec<StrippedWrapperKey>,
}

impl WrapperStripTelemetry {
    #[must_use]
    pub fn any_stripped(&self) -> bool {
        !self.stripped.is_empty()
    }

    /// Structured JSON event safe for logging (contains only tool name, key names, and pointers).
    #[must_use]
    pub fn to_telemetry_json(&self) -> Value {
        let items: Vec<Value> = self
            .stripped
            .iter()
            .map(|entry| json!({"pointer": entry.pointer, "key": entry.key}))
            .collect();
        json!({
            "event": "mcp_tool_arg_wrapper_keys_stripped",
            "tool": self.tool,
            "strippedCount": self.stripped.len(),
            "stripped": items,
        })
    }
}

/// Combined outcome of repairing stringified arguments and stripping stray routing wrapper keys.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolCallSanitizeReport {
    pub modified: bool,
    pub repaired_args: bool,
    pub tail_kind: Option<SafeTailKind>,
    pub trimmed_tail_bytes: usize,
    pub wrapper_strip: WrapperStripTelemetry,
}

impl ToolCallSanitizeReport {
    /// Emits concise structured JSON lines (never raw values) for stderr/spool telemetry.
    #[must_use]
    pub fn telemetry_events(&self) -> Vec<Value> {
        let mut events = Vec::new();
        if self.repaired_args {
            events.push(json!({
                "event": "mcp_tool_args_repaired",
                "tool": self.wrapper_strip.tool,
                "tailKind": self.tail_kind.map(SafeTailKind::as_str),
                "trimmedTailBytes": self.trimmed_tail_bytes,
            }));
        }
        if self.wrapper_strip.any_stripped() {
            events.push(self.wrapper_strip.to_telemetry_json());
        }
        events
    }
}

/// Parses a raw LLM-emitted JSON tool argument string, lexing balanced `{...}` object boundaries,
/// rejecting duplicate keys at any depth, and repairing only provably safe trailing garbage.
pub fn parse_and_repair_tool_args(raw: &str) -> Result<RepairOutcome, RepairError> {
    let bytes = raw.as_bytes();
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .ok_or(RepairError::NotAnObject)?;
    if bytes[start] != b'{' {
        return Err(RepairError::NotAnObject);
    }

    let end = lex_balanced_object_end(bytes, start)?;
    let prefix = &raw[start..=end];
    let tail = &raw[end + 1..];

    let value = parse_object_no_duplicate_keys(prefix.as_bytes())?;
    if tail.trim().is_empty() {
        return Ok(RepairOutcome {
            value,
            repaired: false,
            tail_kind: None,
            trimmed_tail_bytes: 0,
        });
    }

    let tail_kind = classify_safe_tail(tail)?;
    Ok(RepairOutcome {
        value,
        repaired: true,
        tail_kind: Some(tail_kind),
        trimmed_tail_bytes: tail.trim().len(),
    })
}

/// Lexes the exact byte offset of the matching `}` for the `{` at `start`.
fn lex_balanced_object_end(bytes: &[u8], start: usize) -> Result<usize, RepairError> {
    let mut depth: usize = 0;
    let mut in_string = false;
    let mut escaped = false;
    for (idx, &b) in bytes.iter().enumerate().skip(start) {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' => {
                depth = depth.saturating_add(1);
                if depth > MAX_JSON_DEPTH {
                    return Err(RepairError::MaxDepthExceeded);
                }
            }
            b'}' => {
                if depth == 0 {
                    return Err(RepairError::UnbalancedObject);
                }
                depth -= 1;
                if depth == 0 {
                    return Ok(idx);
                }
            }
            _ => {}
        }
    }
    Err(RepairError::UnbalancedObject)
}

/// Strictly parses a JSON object while rejecting duplicate object keys at EVERY nesting depth
/// (including Unicode-escaped duplicates such as `"a"` and `"\u0061"`).
pub fn parse_object_no_duplicate_keys(bytes: &[u8]) -> Result<Value, RepairError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|err| RepairError::InvalidJson(format!("invalid UTF-8: {err}")))?;
    let value: Value =
        serde_json::from_str(text).map_err(|err| RepairError::InvalidJson(err.to_string()))?;
    if !value.is_object() {
        return Err(RepairError::NotAnObject);
    }
    check_no_duplicate_keys(text)?;
    Ok(value)
}

/// Rejects duplicate object keys at EVERY nesting depth in any valid JSON object or array
/// (including Unicode-escaped duplicates such as `"a"` and `"\u0061"`).
pub fn reject_duplicate_keys_in_json(raw: &str) -> Result<(), RepairError> {
    check_no_duplicate_keys(raw)
}

/// Scans an already RFC-8259-validated JSON string and rejects duplicate keys at every object
/// nesting level using `serde_json`'s own string unescaping so Unicode escapes match identically.
fn check_no_duplicate_keys(input: &str) -> Result<(), RepairError> {
    let mut scanner = DupKeyScanner {
        src: input,
        bytes: input.as_bytes(),
        pos: 0,
    };
    scanner.scan_value(0)?;
    Ok(())
}

struct DupKeyScanner<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> DupKeyScanner<'a> {
    fn skip_ws(&mut self) {
        while self
            .bytes
            .get(self.pos)
            .is_some_and(u8::is_ascii_whitespace)
        {
            self.pos += 1;
        }
    }

    fn scan_string_slice(&mut self) -> Result<&'a str, RepairError> {
        let start = self.pos;
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err(RepairError::InvalidJson("expected JSON string".to_owned()));
        }
        self.pos += 1;
        let mut escaped = false;
        while let Some(&b) = self.bytes.get(self.pos) {
            self.pos += 1;
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                return Ok(&self.src[start..self.pos]);
            }
        }
        Err(RepairError::InvalidJson(
            "unterminated JSON string".to_owned(),
        ))
    }

    fn scan_value(&mut self, depth: usize) -> Result<(), RepairError> {
        if depth > MAX_JSON_DEPTH {
            return Err(RepairError::MaxDepthExceeded);
        }
        self.skip_ws();
        match self.bytes.get(self.pos).copied() {
            Some(b'{') => self.scan_object(depth + 1),
            Some(b'[') => self.scan_array(depth + 1),
            Some(b'"') => {
                self.scan_string_slice()?;
                Ok(())
            }
            Some(_) => {
                while let Some(&b) = self.bytes.get(self.pos) {
                    if b.is_ascii_whitespace() || matches!(b, b',' | b'}' | b']') {
                        break;
                    }
                    self.pos += 1;
                }
                Ok(())
            }
            None => Err(RepairError::InvalidJson(
                "unexpected end of JSON".to_owned(),
            )),
        }
    }

    fn scan_object(&mut self, depth: usize) -> Result<(), RepairError> {
        self.pos += 1; // '{'
        let mut seen = HashSet::new();
        loop {
            self.skip_ws();
            if self.bytes.get(self.pos) == Some(&b'}') {
                self.pos += 1;
                return Ok(());
            }
            let raw_key = self.scan_string_slice()?;
            let key: String = serde_json::from_str(raw_key)
                .map_err(|err| RepairError::InvalidJson(err.to_string()))?;
            if !seen.insert(key.clone()) {
                return Err(RepairError::DuplicateKey { key });
            }
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return Err(RepairError::InvalidJson(
                    "expected ':' after object key".to_owned(),
                ));
            }
            self.pos += 1;
            self.scan_value(depth)?;
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(&b',') => self.pos += 1,
                Some(&b'}') => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => {
                    return Err(RepairError::InvalidJson(
                        "expected ',' or '}' in object".to_owned(),
                    ));
                }
            }
        }
    }

    fn scan_array(&mut self, depth: usize) -> Result<(), RepairError> {
        self.pos += 1; // '['
        loop {
            self.skip_ws();
            if self.bytes.get(self.pos) == Some(&b']') {
                self.pos += 1;
                return Ok(());
            }
            self.scan_value(depth)?;
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(&b',') => self.pos += 1,
                Some(&b']') => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => {
                    return Err(RepairError::InvalidJson(
                        "expected ',' or ']' in array".to_owned(),
                    ));
                }
            }
        }
    }
}

/// Validates that `tail` consists solely of provably contentless/single-char closing delimiters
/// or safe leaked tool-description XML markup without any ambiguous parameter tags or payload.
fn classify_safe_tail(tail: &str) -> Result<SafeTailKind, RepairError> {
    let trimmed = tail.trim();
    if trimmed.is_empty() {
        return Err(RepairError::AmbiguousTail {
            reason: "empty tail should not require classification".to_owned(),
        });
    }

    // Fast path: single stray closing delimiter char (`}`, `]`, `)`, `,`, `;`).
    let mut chars = trimmed.chars();
    if let (Some(ch), None) = (chars.next(), chars.next()) {
        if matches!(ch, '}' | ']' | ')' | ',' | ';') {
            return Ok(SafeTailKind::SingleCharDelimiter);
        }
        return Err(RepairError::AmbiguousTail {
            reason: format!("unexpected single trailing character '{ch}'"),
        });
    }

    let mut rest = trimmed;
    let mut saw_delimiter = false;
    let mut closer_count = 0usize;
    let mut saw_contentless_markup = false;
    let mut saw_description_markup = false;

    while !rest.is_empty() {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        if let Some(first) = rest.as_bytes().first().copied() {
            if matches!(first, b'}' | b']' | b')') {
                closer_count += 1;
                if closer_count > MAX_STRAY_CLOSERS {
                    return Err(RepairError::AmbiguousTail {
                        reason: "excessive stray closing delimiters".to_owned(),
                    });
                }
                saw_delimiter = true;
                rest = &rest[1..];
                continue;
            }
            if first == b'<' {
                let (next, kind) = consume_safe_xml_unit(rest)?;
                match kind {
                    XmlUnitKind::Contentless => saw_contentless_markup = true,
                    XmlUnitKind::DescriptionBlock => saw_description_markup = true,
                }
                rest = next;
                continue;
            }
            return Err(RepairError::AmbiguousTail {
                reason: "non-markup trailing content after JSON object".to_owned(),
            });
        }
    }

    match (
        saw_delimiter,
        closer_count,
        saw_description_markup,
        saw_contentless_markup,
    ) {
        (true, 1, false, false) => Ok(SafeTailKind::SingleCharDelimiter),
        (true, _, false, false) => Ok(SafeTailKind::RepeatedClosingDelimiters),
        (false, _, false, true) => Ok(SafeTailKind::ContentlessMarkup),
        (false, _, true, _) => Ok(SafeTailKind::ToolDescriptionMarkup),
        (true, _, true, _) | (true, _, false, true) => Ok(SafeTailKind::DelimiterAndMarkup),
        (false, _, false, false) => Err(RepairError::AmbiguousTail {
            reason: "unclassified trailing content".to_owned(),
        }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum XmlUnitKind {
    Contentless,
    DescriptionBlock,
}

fn strip_xml_namespace(tag: &str) -> &str {
    tag.rsplit_once(':').map_or(tag, |(_, local)| local)
}

fn is_valid_xml_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
}

fn is_ambiguous_parameter_tag(tag: &str) -> bool {
    let local = strip_xml_namespace(tag).to_ascii_lowercase();
    AMBIGUOUS_PARAMETER_TAGS.contains(&local.as_str())
        || local.contains("param")
        || local.contains("arg")
        || local.ends_with("_key")
        || local.ends_with("_value")
        || local.ends_with("_field")
        || local.ends_with("_input")
}

fn is_safe_description_tag(tag: &str) -> bool {
    let local = strip_xml_namespace(tag).to_ascii_lowercase();
    SAFE_DESCRIPTION_MARKUP_TAGS.contains(&local.as_str())
}

/// Consumes one safe XML unit starting at `<`:
/// - `<!-- ... -->` comment (only if it contains no parameter tags)
/// - `</tag>` closing tag (only if `tag` is NOT a parameter tag)
/// - `<tag/>` self-closing tag (only if `tag` has no attributes and is NOT a parameter tag)
/// - `<desc_tag>...</desc_tag>` balanced allowlisted tool-description block whose body has no
///   nested parameter tags and no raw JSON key-value payloads.
fn consume_safe_xml_unit(input: &str) -> Result<(&str, XmlUnitKind), RepairError> {
    if let Some(after_open) = input.strip_prefix("<!--") {
        let Some(end_idx) = after_open.find("-->") else {
            return Err(RepairError::AmbiguousTail {
                reason: "unclosed XML comment".to_owned(),
            });
        };
        let comment_body = &after_open[..end_idx];
        if contains_ambiguous_tag_or_json(comment_body) {
            return Err(RepairError::AmbiguousTail {
                reason: "XML comment contains parameter-like markup".to_owned(),
            });
        }
        return Ok((&after_open[end_idx + 3..], XmlUnitKind::Contentless));
    }

    let Some(gt) = input.find('>') else {
        return Err(RepairError::AmbiguousTail {
            reason: "unclosed XML tag".to_owned(),
        });
    };
    let inner = input[1..gt].trim();
    let after = &input[gt + 1..];

    // Closing tag: `</name>`
    if let Some(closing) = inner.strip_prefix('/') {
        let name = closing.trim();
        if !is_valid_xml_name(name) {
            return Err(RepairError::AmbiguousTail {
                reason: "malformed XML closing tag".to_owned(),
            });
        }
        if is_ambiguous_parameter_tag(name) {
            return Err(RepairError::AmbiguousTail {
                reason: format!("ambiguous parameter closing tag '</{name}>'"),
            });
        }
        return Ok((after, XmlUnitKind::Contentless));
    }

    // Self-closing tag: `<name/>` (no attributes allowed — attributes may hold parameter values)
    if let Some(self_closing) = inner.strip_suffix('/') {
        let name = self_closing.trim();
        if !is_valid_xml_name(name) {
            return Err(RepairError::AmbiguousTail {
                reason: "self-closing tag with attributes or invalid name".to_owned(),
            });
        }
        if is_ambiguous_parameter_tag(name) {
            return Err(RepairError::AmbiguousTail {
                reason: format!("ambiguous parameter tag '<{name}/>'"),
            });
        }
        return Ok((after, XmlUnitKind::Contentless));
    }

    // Opening tag: ONLY allowlisted attribute-less tool-description markup blocks are accepted.
    if !is_valid_xml_name(inner) {
        return Err(RepairError::AmbiguousTail {
            reason: "opening XML tag with attributes or unexpected syntax".to_owned(),
        });
    }
    if !is_safe_description_tag(inner) {
        return Err(RepairError::AmbiguousTail {
            reason: format!("ambiguous opening tag '<{inner}>'"),
        });
    }
    let close_marker = format!("</{inner}>");
    let Some(close_idx) = after.find(&close_marker) else {
        return Err(RepairError::AmbiguousTail {
            reason: format!("unclosed tool-description tag '<{inner}>'"),
        });
    };
    let body = &after[..close_idx];
    if contains_ambiguous_tag_or_json(body) {
        return Err(RepairError::AmbiguousTail {
            reason: format!(
                "tool-description block '<{inner}>' contains ambiguous parameter or JSON content"
            ),
        });
    }
    Ok((
        &after[close_idx + close_marker.len()..],
        XmlUnitKind::DescriptionBlock,
    ))
}

/// Checks whether text inside a description block or comment contains nested `<...>` tags,
/// attribute/key-value assignments, or JSON payloads that make stripping unsafe.
fn contains_ambiguous_tag_or_json(body: &str) -> bool {
    if body.contains('{') || body.contains('}') || body.contains('=') || body.contains("\":") {
        return true;
    }
    let mut rest = body;
    while let Some(lt) = rest.find('<') {
        rest = &rest[lt + 1..];
        let end = rest.find('>').unwrap_or(rest.len());
        let token = rest[..end]
            .trim()
            .trim_start_matches('/')
            .trim_end_matches('/');
        let tag_name = token.split_whitespace().next().unwrap_or("");
        if !tag_name.is_empty()
            && (is_ambiguous_parameter_tag(tag_name)
                || !is_safe_description_tag(tag_name)
                || token.contains('='))
        {
            return true;
        }
        if end < rest.len() {
            rest = &rest[end + 1..];
        } else {
            return true;
        }
    }
    false
}

/// Recursively strips stray string-valued routing wrapper keys (`namespace`, `toolName`) from
/// `arguments` whenever not declared in `declared`, returning structured telemetry without values.
pub fn strip_routing_wrapper_keys(
    arguments: &mut Value,
    tool: Option<&str>,
    declared: Option<&DeclaredKeyPaths>,
) -> WrapperStripTelemetry {
    let mut telemetry = WrapperStripTelemetry {
        tool: tool.map(str::to_owned),
        stripped: Vec::new(),
    };
    strip_wrapper_walk(arguments, "", 0, declared, &mut telemetry.stripped);
    telemetry
}

fn strip_wrapper_walk(
    value: &mut Value,
    prefix: &str,
    depth: usize,
    declared: Option<&DeclaredKeyPaths>,
    stripped: &mut Vec<StrippedWrapperKey>,
) {
    if depth >= MAX_JSON_DEPTH {
        return;
    }
    match value {
        Value::Object(map) => {
            let mut to_remove = Vec::new();
            for (k, v) in map.iter() {
                if ROUTING_WRAPPER_KEYS.contains(&k.as_str()) && v.is_string() {
                    let ptr = format!("{prefix}/{}", escape_pointer_segment(k));
                    let wildcard_ptr = wildcard_array_indices(&ptr);
                    let allowed =
                        declared.is_some_and(|d| d.allows(&ptr) || d.allows(&wildcard_ptr));
                    if !allowed {
                        to_remove.push((k.clone(), ptr));
                    }
                }
            }
            for (key, pointer) in to_remove {
                map.remove(&key);
                stripped.push(StrippedWrapperKey { pointer, key });
            }
            for (k, v) in map.iter_mut() {
                let next_prefix = format!("{prefix}/{}", escape_pointer_segment(k));
                strip_wrapper_walk(v, &next_prefix, depth + 1, declared, stripped);
            }
        }
        Value::Array(items) => {
            for (idx, item) in items.iter_mut().enumerate() {
                let next_prefix = format!("{prefix}/{idx}");
                strip_wrapper_walk(item, &next_prefix, depth + 1, declared, stripped);
            }
        }
        _ => {}
    }
}

fn wildcard_array_indices(pointer: &str) -> String {
    pointer
        .split('/')
        .map(|seg| {
            if !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_digit()) {
                "*"
            } else {
                seg
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Repairs stringified LLM `params.arguments` (if present) and strips stray nested routing wrapper
/// keys (`namespace`, `toolName`) on a single JSON-RPC `tools/call` message.
pub fn sanitize_tools_call_message(
    message: &mut Value,
    declared: Option<&DeclaredKeyPaths>,
) -> Result<ToolCallSanitizeReport, RepairError> {
    if message.get("method").and_then(Value::as_str) != Some("tools/call") {
        return Ok(ToolCallSanitizeReport::default());
    }
    let tool = message
        .pointer("/params/name")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let Some(params) = message.get_mut("params").and_then(Value::as_object_mut) else {
        return Ok(ToolCallSanitizeReport::default());
    };
    let Some(arguments) = params.get_mut("arguments") else {
        return Ok(ToolCallSanitizeReport::default());
    };

    let mut report = ToolCallSanitizeReport::default();
    if let Value::String(raw) = arguments {
        let outcome = parse_and_repair_tool_args(raw)?;
        *arguments = outcome.value;
        report.modified = true;
        report.repaired_args = outcome.repaired;
        report.tail_kind = outcome.tail_kind;
        report.trimmed_tail_bytes = outcome.trimmed_tail_bytes;
    }

    if arguments.is_object() {
        let wrapper_strip = strip_routing_wrapper_keys(arguments, tool.as_deref(), declared);
        if wrapper_strip.any_stripped() {
            report.modified = true;
        }
        report.wrapper_strip = wrapper_strip;
    } else if report.wrapper_strip.tool.is_none() {
        report.wrapper_strip.tool = tool;
    }

    Ok(report)
}

#[cfg(test)]
#[path = "tool_arg_repair_tests.rs"]
mod tests;

//! MCP schema sanitizer, diet, and nested payload guard (PRD Part 2-03 §1.1 & §3.2).
//!
//! Pure-logic hardening for third-party / external MCP tool schemas and structured tool payloads:
//! - Rejects external `file://`, `http(s)://`, `../`, and non-pointer `$ref`/`$dynamicRef`/
//!   `$recursiveRef` and non-standard `$schema` URIs fail-closed (SSRF/LFI defense).
//! - Walks schemas in a keyword-aware manner so user properties named `$ref` or
//!   `additionalProperties` and literal data inside `const`/`enum`/`default`/`examples` are never
//!   misinterpreted as schema keywords.
//! - Bounds recursion depth, expanded node count, and serialized byte size during `$ref`
//!   normalization to defeat DAG expansion / stack-overflow DoS attacks.
//! - Applies schema diet & combinator flattening (`sanitizer_diet.rs`) and deterministic key
//!   sorting for KV-cache prefix stability.
//! - Re-exports depth-32 nested image stripping and 200-key object capping (`payload_guard.rs`).

use serde_json::{Map, Value, json};

#[path = "payload_guard.rs"]
mod payload_guard;
#[path = "sanitizer_diet.rs"]
mod sanitizer_diet;

pub use payload_guard::{
    MAX_NESTING_DEPTH, MAX_OBJECT_KEYS, MAX_PAYLOAD_NODES, PayloadSanitizeOptions,
    PayloadSanitizeReport, sanitize_mcp_payload, sanitize_mcp_payload_with_options,
};

/// Maximum JSON nesting depth allowed during schema sanitization and `$ref` expansion.
pub const MAX_SCHEMA_DEPTH: usize = 64;
/// Maximum total JSON nodes allowed while expanding/sanitizing a schema (DAG DoS guard).
pub const MAX_SCHEMA_NODES: usize = 4_096;
/// Maximum serialized byte size allowed during schema sanitization.
pub const MAX_SCHEMA_BYTES: usize = 256 * 1024;
/// Maximum nested `$ref` hop depth before treating a reference chain as cyclic.
const MAX_REF_HOPS: usize = 32;

/// Standard JSON Schema draft meta-schema URIs allowed in `$schema` (and stripped during diet).
const ALLOWED_STANDARD_META_SCHEMAS: &[&str] = &[
    "http://json-schema.org/draft-04/schema",
    "http://json-schema.org/draft-04/schema#",
    "http://json-schema.org/draft-06/schema",
    "http://json-schema.org/draft-06/schema#",
    "http://json-schema.org/draft-07/schema",
    "http://json-schema.org/draft-07/schema#",
    "https://json-schema.org/draft/2019-09/schema",
    "https://json-schema.org/draft/2019-09/schema#",
    "https://json-schema.org/draft/2020-12/schema",
    "https://json-schema.org/draft/2020-12/schema#",
];

/// Map-of-schemas keywords whose keys are user property/definition names, never schema keywords.
const SCHEMA_MAP_KEYWORDS: &[&str] = &[
    "properties",
    "patternProperties",
    "$defs",
    "definitions",
    "dependentSchemas",
];

/// Single child schema keywords.
pub(super) const SINGLE_SCHEMA_KEYWORDS: &[&str] = &[
    "additionalProperties",
    "items",
    "additionalItems",
    "contains",
    "contentSchema",
    "not",
    "if",
    "then",
    "else",
    "propertyNames",
    "unevaluatedItems",
    "unevaluatedProperties",
];

/// Array-of-schemas keywords.
pub(super) const SCHEMA_ARRAY_KEYWORDS: &[&str] = &["anyOf", "oneOf", "allOf", "prefixItems"];

/// Literal data keywords whose contents must never be treated as schema keywords.
const DATA_KEYWORDS: &[&str] = &["const", "enum", "default", "examples"];

/// Reference keywords: only local JSON pointers into the same document are accepted.
const REF_KEYWORDS: &[&str] = &["$ref", "$dynamicRef", "$recursiveRef"];

/// Keywords that set a base URI, name an anchor or carry vocabulary metadata. They are dropped
/// from the output so no later resolver can rebase a reference onto another document.
const IDENTITY_KEYWORDS: &[&str] = &[
    "$id",
    "$anchor",
    "$dynamicAnchor",
    "$recursiveAnchor",
    "$vocabulary",
    "$comment",
];

/// JSON Schema primitive type names a collapsed cyclic reference may keep.
const SCHEMA_TYPE_NAMES: &[&str] = &[
    "object", "array", "string", "number", "integer", "boolean", "null",
];

/// Errors returned by [`sanitize_mcp_schema`] and [`sanitize_mcp_schema_with_options`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaSanitizeError {
    InvalidSchemaRoot,
    ExternalRefRejected { field: &'static str, value: String },
    UnresolvedRef { value: String },
    TopLevelCombinatorRejected { keyword: &'static str },
    DepthLimitExceeded { max_depth: usize },
    NodeBudgetExceeded { max_nodes: usize },
    ByteBudgetExceeded { max_bytes: usize },
}

impl std::fmt::Display for SchemaSanitizeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidSchemaRoot => write!(f, "schema root must be a JSON object"),
            Self::ExternalRefRejected { field, value } => {
                write!(f, "rejected external or unsafe {field}: {value}")
            }
            Self::UnresolvedRef { value } => {
                write!(
                    f,
                    "rejected $ref that does not resolve in this schema: {value}"
                )
            }
            Self::TopLevelCombinatorRejected { keyword } => {
                write!(f, "rejected unsupported top-level combinator: {keyword}")
            }
            Self::DepthLimitExceeded { max_depth } => {
                write!(f, "schema nesting depth exceeded limit ({max_depth})")
            }
            Self::NodeBudgetExceeded { max_nodes } => {
                write!(f, "schema node budget exceeded limit ({max_nodes})")
            }
            Self::ByteBudgetExceeded { max_bytes } => {
                write!(f, "schema byte budget exceeded limit ({max_bytes})")
            }
        }
    }
}

impl std::error::Error for SchemaSanitizeError {}

/// Options controlling [`sanitize_mcp_schema_with_options`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchemaSanitizeOptions {
    /// Strip non-string `enum` values (provider-safe default; set `false` to retain numeric/null enums).
    pub strip_non_string_enums: bool,
    pub max_depth: usize,
    pub max_nodes: usize,
    pub max_bytes: usize,
}

impl Default for SchemaSanitizeOptions {
    fn default() -> Self {
        Self {
            strip_non_string_enums: true,
            max_depth: MAX_SCHEMA_DEPTH,
            max_nodes: MAX_SCHEMA_NODES,
            max_bytes: MAX_SCHEMA_BYTES,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct SchemaBudget {
    max_depth: usize,
    max_nodes: usize,
    max_bytes: usize,
    nodes: usize,
    bytes: usize,
}

impl SchemaBudget {
    fn new(opts: SchemaSanitizeOptions) -> Self {
        Self {
            max_depth: opts.max_depth,
            max_nodes: opts.max_nodes,
            max_bytes: opts.max_bytes,
            nodes: 0,
            bytes: 0,
        }
    }

    fn check_depth(&self, depth: usize) -> Result<(), SchemaSanitizeError> {
        if depth > self.max_depth {
            return Err(SchemaSanitizeError::DepthLimitExceeded {
                max_depth: self.max_depth,
            });
        }
        Ok(())
    }

    fn charge_node(&mut self, extra_bytes: usize) -> Result<(), SchemaSanitizeError> {
        self.nodes = self.nodes.saturating_add(1);
        if self.nodes > self.max_nodes {
            return Err(SchemaSanitizeError::NodeBudgetExceeded {
                max_nodes: self.max_nodes,
            });
        }
        self.charge_bytes(extra_bytes)
    }

    /// Charges serialized bytes only. Literal scalars cost bytes, never nodes, so a long enum of
    /// short strings fits while the byte budget still bounds it.
    fn charge_bytes(&mut self, extra_bytes: usize) -> Result<(), SchemaSanitizeError> {
        self.bytes = self.bytes.saturating_add(extra_bytes);
        if self.bytes > self.max_bytes {
            return Err(SchemaSanitizeError::ByteBudgetExceeded {
                max_bytes: self.max_bytes,
            });
        }
        Ok(())
    }

    fn charge_key(&mut self, key: &str) -> Result<(), SchemaSanitizeError> {
        self.charge_bytes(key.len().saturating_add(4))
    }

    fn charge_data_value(
        &mut self,
        value: &Value,
        depth: usize,
    ) -> Result<(), SchemaSanitizeError> {
        self.check_depth(depth)?;
        match value {
            Value::Null => self.charge_bytes(4),
            Value::Bool(b) => self.charge_bytes(if *b { 4 } else { 5 }),
            Value::Number(n) => self.charge_bytes(n.to_string().len()),
            Value::String(s) => self.charge_bytes(s.len().saturating_add(2)),
            Value::Array(items) => {
                self.charge_node(2)?;
                for item in items {
                    self.charge_data_value(item, depth + 1)?;
                }
                Ok(())
            }
            Value::Object(map) => {
                self.charge_node(2)?;
                for (k, v) in map {
                    self.charge_key(k)?;
                    self.charge_data_value(v, depth + 1)?;
                }
                Ok(())
            }
        }
    }
}

/// Deterministic recursive key sort for KV-cache prefix stability (even under `serde_json/preserve_order`).
pub fn sort_json_keys(value: Value) -> Value {
    sort_json_keys_bounded(value, 0, MAX_SCHEMA_DEPTH.saturating_mul(2))
}

fn sort_json_keys_bounded(value: Value, depth: usize, max_depth: usize) -> Value {
    if depth >= max_depth {
        return value;
    }
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|(a, _), (b, _)| a.cmp(b));
            let mut out = Map::with_capacity(entries.len());
            for (k, v) in entries {
                out.insert(k, sort_json_keys_bounded(v, depth + 1, max_depth));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| sort_json_keys_bounded(item, depth + 1, max_depth))
                .collect(),
        ),
        other => other,
    }
}

/// Compact canonical JSON string with recursively sorted object keys (depth-bounded like
/// [`sort_json_keys`]).
pub fn canonical_json_string(value: &Value) -> String {
    sort_json_keys(value.clone()).to_string()
}

/// Sanitizes an external MCP tool `inputSchema` with default diet and security rules.
pub fn sanitize_mcp_schema(schema: Value) -> Result<Value, SchemaSanitizeError> {
    sanitize_mcp_schema_with_options(schema, SchemaSanitizeOptions::default())
}

/// Sanitizes an external MCP tool `inputSchema` with explicit options.
pub fn sanitize_mcp_schema_with_options(
    schema: Value,
    opts: SchemaSanitizeOptions,
) -> Result<Value, SchemaSanitizeError> {
    let mut normalized = normalize_bounded_schema_for_hint(&schema, opts)?;
    sanitizer_diet::diet_schema_node(&mut normalized, false, opts, 0)?;

    let Some(root_obj) = normalized.as_object_mut() else {
        return Err(SchemaSanitizeError::InvalidSchemaRoot);
    };
    sanitizer_diet::finalize_root(root_obj)?;

    let sorted = sort_json_keys_bounded(normalized, 0, opts.max_depth.saturating_add(4));
    let serialized_len = sorted.to_string().len();
    if serialized_len > opts.max_bytes {
        return Err(SchemaSanitizeError::ByteBudgetExceeded {
            max_bytes: opts.max_bytes,
        });
    }
    Ok(sorted)
}

/// Bounded pre-pass shared with `shapes::invalid_params_schema_hint`:
/// validates root object, runs keyword-aware external `$ref`/`$schema` rejection, and normalizes
/// internal local `$ref`s under strict depth, node, and byte budgets without losing numeric enums
/// or non-flattened combinators needed by `invalid_params` hints.
pub(crate) fn normalize_bounded_schema_for_hint(
    schema: &Value,
    opts: SchemaSanitizeOptions,
) -> Result<Value, SchemaSanitizeError> {
    if !schema.is_object() {
        return Err(SchemaSanitizeError::InvalidSchemaRoot);
    }
    let mut validation_budget = SchemaBudget::new(opts);
    validate_schema_node(schema, 0, &mut validation_budget)?;

    let mut expand_budget = SchemaBudget::new(opts);
    let mut active = Vec::new();
    let mut expanded = expand_schema_node(schema, schema, 0, &mut active, &mut expand_budget)?;
    if let Some(obj) = expanded.as_object_mut() {
        obj.remove("$defs");
        obj.remove("definitions");
        obj.remove("$schema");
    }
    Ok(expanded)
}

fn contains_unsafe_ref_pattern(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    lower.contains("file://")
        || lower.contains("http://")
        || lower.contains("https://")
        || lower.contains("://")
        || lower.contains("data:")
        || lower.contains("../")
        || lower.contains("..\\")
        || lower.contains("%2e%2e")
}

fn validate_local_ref(field: &'static str, value: &Value) -> Result<(), SchemaSanitizeError> {
    let Some(raw) = value.as_str() else {
        return Err(SchemaSanitizeError::ExternalRefRejected {
            field,
            value: value.to_string(),
        });
    };
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || contains_unsafe_ref_pattern(trimmed)
        || (trimmed != "#" && !trimmed.starts_with("#/"))
    {
        return Err(SchemaSanitizeError::ExternalRefRejected {
            field,
            value: raw.to_owned(),
        });
    }
    Ok(())
}

fn validate_schema_meta(value: &Value) -> Result<(), SchemaSanitizeError> {
    let Some(raw) = value.as_str() else {
        return Err(SchemaSanitizeError::ExternalRefRejected {
            field: "$schema",
            value: value.to_string(),
        });
    };
    let trimmed = raw.trim();
    if ALLOWED_STANDARD_META_SCHEMAS.contains(&trimmed) {
        return Ok(());
    }
    Err(SchemaSanitizeError::ExternalRefRejected {
        field: "$schema",
        value: raw.to_owned(),
    })
}

fn ref_field(key: &str) -> Option<&'static str> {
    REF_KEYWORDS.iter().copied().find(|kw| *kw == key)
}

/// Checks literal data under an unknown, vendor, or non-schema keyword under the shared budget.
/// Generic resolvers follow a `$ref` in any object, so every string ref keyword must still be a
/// local pointer and every `$schema` an allowlisted draft. Returns `Ok(true)` if any valid local
/// ref keyword was present (so callers can drop the field rather than leave a dangling `$ref`).
fn validate_and_charge_unknown_value(
    value: &Value,
    depth: usize,
    budget: &mut SchemaBudget,
) -> Result<bool, SchemaSanitizeError> {
    budget.check_depth(depth)?;
    match value {
        Value::Object(map) => {
            budget.charge_node(2)?;
            let mut has_ref = false;
            for (k, v) in map {
                budget.charge_key(k)?;
                if let Some(field) = ref_field(k)
                    && v.is_string()
                {
                    validate_local_ref(field, v)?;
                    has_ref = true;
                } else if k == "$schema" && v.is_string() {
                    validate_schema_meta(v)?;
                }
                if validate_and_charge_unknown_value(v, depth + 1, budget)? {
                    has_ref = true;
                }
            }
            Ok(has_ref)
        }
        Value::Array(items) => {
            budget.charge_node(2)?;
            let mut has_ref = false;
            for item in items {
                if validate_and_charge_unknown_value(item, depth + 1, budget)? {
                    has_ref = true;
                }
            }
            Ok(has_ref)
        }
        scalar => {
            budget.charge_data_value(scalar, depth)?;
            Ok(false)
        }
    }
}

fn validate_unknown_value(
    value: &Value,
    depth: usize,
    budget: &mut SchemaBudget,
) -> Result<(), SchemaSanitizeError> {
    validate_and_charge_unknown_value(value, depth, budget).map(|_| ())
}

/// Keyword-aware recursive validator for schema nodes.
fn validate_schema_node(
    node: &Value,
    depth: usize,
    budget: &mut SchemaBudget,
) -> Result<(), SchemaSanitizeError> {
    budget.check_depth(depth)?;
    let Some(obj) = node.as_object() else {
        return validate_unknown_value(node, depth, budget);
    };
    budget.charge_node(2)?;
    for (k, v) in obj {
        budget.charge_key(k)?;
        match k.as_str() {
            key if ref_field(key).is_some() => {
                if let Some(field) = ref_field(key) {
                    validate_local_ref(field, v)?;
                }
            }
            "$schema" => validate_schema_meta(v)?,
            key if DATA_KEYWORDS.contains(&key) => {
                budget.charge_data_value(v, depth + 1)?;
            }
            key if SCHEMA_MAP_KEYWORDS.contains(&key) => {
                if let Some(map) = v.as_object() {
                    budget.charge_node(2)?;
                    for (prop_name, child) in map {
                        budget.charge_key(prop_name)?;
                        validate_schema_node(child, depth + 1, budget)?;
                    }
                } else {
                    validate_unknown_value(v, depth + 1, budget)?;
                }
            }
            "dependencies" => {
                if let Some(map) = v.as_object() {
                    budget.charge_node(2)?;
                    for (dep_name, dep_val) in map {
                        budget.charge_key(dep_name)?;
                        if dep_val.is_object() || dep_val.is_boolean() {
                            validate_schema_node(dep_val, depth + 1, budget)?;
                        } else {
                            validate_unknown_value(dep_val, depth + 1, budget)?;
                        }
                    }
                } else {
                    validate_unknown_value(v, depth + 1, budget)?;
                }
            }
            key if SINGLE_SCHEMA_KEYWORDS.contains(&key) => {
                // Drafts 4-7 spell a tuple as an `items` (or `additionalItems`) array of schemas.
                if let Some(items) = v.as_array() {
                    budget.charge_node(2)?;
                    for item in items {
                        validate_schema_node(item, depth + 1, budget)?;
                    }
                } else {
                    validate_schema_node(v, depth + 1, budget)?;
                }
            }
            key if SCHEMA_ARRAY_KEYWORDS.contains(&key) => {
                if let Some(items) = v.as_array() {
                    budget.charge_node(2)?;
                    for item in items {
                        validate_schema_node(item, depth + 1, budget)?;
                    }
                } else {
                    validate_unknown_value(v, depth + 1, budget)?;
                }
            }
            _ => {
                validate_unknown_value(v, depth + 1, budget)?;
            }
        }
    }
    Ok(())
}

/// Decodes the `%XX` escapes a JSON pointer carries inside a URI fragment (RFC 6901 §6).
fn percent_decode_fragment(fragment: &str) -> Option<String> {
    if !fragment.contains('%') {
        return Some(fragment.to_owned());
    }
    let bytes = fragment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'%' {
            let hex = fragment.get(idx + 1..idx + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            idx += 3;
        } else {
            out.push(bytes[idx]);
            idx += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn lookup_local_pointer<'a>(root: &'a Value, reference: &str) -> Option<&'a Value> {
    let pointer = percent_decode_fragment(reference.trim().strip_prefix('#')?)?;
    if pointer.is_empty() {
        return Some(root);
    }
    root.pointer(&pointer)
}

/// The `$ref` targets being inlined, by identity, so every spelling of one pointer is the same
/// target for cycle detection.
type ActiveTargets = Vec<usize>;

fn target_identity(target: &Value) -> usize {
    std::ptr::from_ref(target) as usize
}

/// Keys a schema node never carries into the output: definitions (inlined), references (resolved
/// or dropped), `$schema` and identity keywords. Draft-04 `id` counts when it holds a string.
fn is_dropped_schema_key(key: &str, value: &Value) -> bool {
    matches!(key, "$defs" | "definitions" | "$schema")
        || REF_KEYWORDS.contains(&key)
        || IDENTITY_KEYWORDS.contains(&key)
        || (key == "id" && value.is_string())
}

/// The `type` a collapsed cyclic reference keeps. Only well-formed type names are copied, so a
/// hostile target cannot multiply a large `type` value through every cycle site.
fn collapsed_type(target: &Value, ref_str: &str) -> Option<Value> {
    let is_type_name = |v: &Value| v.as_str().is_some_and(|s| SCHEMA_TYPE_NAMES.contains(&s));
    match target.get("type") {
        Some(kind) if is_type_name(kind) => return Some(kind.clone()),
        Some(Value::Array(kinds))
            if !kinds.is_empty()
                && kinds.len() <= SCHEMA_TYPE_NAMES.len()
                && kinds.iter().all(is_type_name) =>
        {
            return Some(Value::Array(kinds.clone()));
        }
        Some(_) => return None,
        None => {}
    }
    (ref_str == "#" || target.get("properties").is_some()).then(|| json!("object"))
}

/// Walks literal data once under the shared expansion budget and reports whether it names any
/// ref keyword (`$ref`, `$dynamicRef`, `$recursiveRef`). Charging every visited node and scalar
/// keeps repeated refs to a target with a dropped data blob bounded by the same budget.
fn charge_data_and_names_ref(
    value: &Value,
    depth: usize,
    budget: &mut SchemaBudget,
) -> Result<bool, SchemaSanitizeError> {
    budget.check_depth(depth)?;
    match value {
        Value::Object(map) => {
            budget.charge_node(2)?;
            for (k, v) in map {
                budget.charge_key(k)?;
                if ref_field(k).is_some() && v.is_string() {
                    return Ok(true);
                }
                if charge_data_and_names_ref(v, depth + 1, budget)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        Value::Array(items) => {
            budget.charge_node(2)?;
            for item in items {
                if charge_data_and_names_ref(item, depth + 1, budget)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        scalar => {
            budget.charge_data_value(scalar, depth)?;
            Ok(false)
        }
    }
}

/// Keyword-aware, budget-bounded internal `$ref` expansion.
///
/// Every expanded object has its own ref keywords and `$schema` checked before inlining or
/// dropping, so targets reached via a `$ref` into literal data still fail closed with
/// `ExternalRefRejected` on non-local refs or external meta-schemas, without a separate
/// per-target validation pass.
fn expand_schema_node(
    root: &Value,
    node: &Value,
    depth: usize,
    active: &mut ActiveTargets,
    budget: &mut SchemaBudget,
) -> Result<Value, SchemaSanitizeError> {
    budget.check_depth(depth)?;
    let Some(obj) = node.as_object() else {
        if node.is_boolean() {
            budget.charge_data_value(node, depth)?;
            return Ok(node.clone());
        }
        if validate_and_charge_unknown_value(node, depth, budget)? {
            return Ok(Value::Object(Map::new()));
        }
        return Ok(node.clone());
    };
    budget.charge_node(2)?;
    for (k, v) in obj {
        if let Some(field) = ref_field(k) {
            validate_local_ref(field, v)?;
        } else if k == "$schema" {
            validate_schema_meta(v)?;
        }
    }
    let Some(ref_str) = obj.get("$ref").and_then(Value::as_str) else {
        let mut out = Map::with_capacity(obj.len());
        expand_siblings_into(root, obj, &mut out, depth, active, budget)?;
        return Ok(Value::Object(out));
    };

    // Fail closed: a reference must land on a schema inside this document.
    let unresolved = || SchemaSanitizeError::UnresolvedRef {
        value: ref_str.to_owned(),
    };
    let target = lookup_local_pointer(root, ref_str).ok_or_else(unresolved)?;
    if !target.is_object() && !target.is_boolean() {
        return Err(unresolved());
    }

    let identity = target_identity(target);
    let is_cycle = active.contains(&identity) || active.len() >= MAX_REF_HOPS;
    if is_cycle {
        let mut collapsed = Map::new();
        if let Some(kind) = collapsed_type(target, ref_str) {
            budget.charge_data_value(&kind, depth + 1)?;
            collapsed.insert("type".to_owned(), kind);
        }
        expand_siblings_into(root, obj, &mut collapsed, depth, active, budget)?;
        return Ok(Value::Object(collapsed));
    }

    active.push(identity);
    let resolved = expand_schema_node(root, target, depth + 1, active, budget);
    active.pop();
    let resolved = resolved?;
    // Keywords written next to `$ref` win over the target's own.
    let mut siblings = Map::new();
    expand_siblings_into(root, obj, &mut siblings, depth, active, budget)?;
    match resolved {
        Value::Object(mut merged) => {
            merged.extend(siblings);
            Ok(Value::Object(merged))
        }
        // `true` accepts anything, so the sibling keywords are the whole constraint.
        Value::Bool(true) if !siblings.is_empty() => Ok(Value::Object(siblings)),
        other => Ok(other),
    }
}

/// Expands every keyword of `obj` that the output keeps into `out`, leaving keys already in
/// `out` alone.
fn expand_siblings_into(
    root: &Value,
    obj: &Map<String, Value>,
    out: &mut Map<String, Value>,
    depth: usize,
    active: &mut ActiveTargets,
    budget: &mut SchemaBudget,
) -> Result<(), SchemaSanitizeError> {
    for (k, v) in obj {
        if is_dropped_schema_key(k, v) || out.contains_key(k) {
            continue;
        }
        if let Some(expanded) = expand_schema_field(root, k, v, depth + 1, active, budget)? {
            out.insert(k.clone(), expanded);
        }
    }
    Ok(())
}

fn expand_schema_field(
    root: &Value,
    key: &str,
    val: &Value,
    depth: usize,
    active: &mut ActiveTargets,
    budget: &mut SchemaBudget,
) -> Result<Option<Value>, SchemaSanitizeError> {
    budget.check_depth(depth)?;
    budget.charge_key(key)?;
    // Literal data is kept as written unless it names a `$ref`: generic resolvers follow a
    // `$ref` in any object, and once definitions are inlined it would dangle anyway.
    if DATA_KEYWORDS.contains(&key) {
        if charge_data_and_names_ref(val, depth, budget)? {
            return Ok(None);
        }
        return Ok(Some(val.clone()));
    }
    if SCHEMA_MAP_KEYWORDS.contains(&key)
        && let Some(map) = val.as_object()
    {
        budget.charge_node(2)?;
        let mut out = Map::with_capacity(map.len());
        for (prop_name, child) in map {
            budget.charge_key(prop_name)?;
            out.insert(
                prop_name.clone(),
                expand_schema_node(root, child, depth + 1, active, budget)?,
            );
        }
        return Ok(Some(Value::Object(out)));
    }
    if key == "dependencies"
        && let Some(map) = val.as_object()
    {
        budget.charge_node(2)?;
        let mut out = Map::with_capacity(map.len());
        for (dep_name, dep_val) in map {
            budget.charge_key(dep_name)?;
            if dep_val.is_object() || dep_val.is_boolean() {
                out.insert(
                    dep_name.clone(),
                    expand_schema_node(root, dep_val, depth + 1, active, budget)?,
                );
            } else if !validate_and_charge_unknown_value(dep_val, depth + 1, budget)? {
                out.insert(dep_name.clone(), dep_val.clone());
            }
        }
        return Ok(Some(Value::Object(out)));
    }
    let schema_array = SCHEMA_ARRAY_KEYWORDS.contains(&key)
        || (SINGLE_SCHEMA_KEYWORDS.contains(&key) && val.is_array());
    if schema_array && let Some(items) = val.as_array() {
        budget.charge_node(2)?;
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            out.push(expand_schema_node(root, item, depth + 1, active, budget)?);
        }
        return Ok(Some(Value::Array(out)));
    }
    if SINGLE_SCHEMA_KEYWORDS.contains(&key) {
        return expand_schema_node(root, val, depth, active, budget).map(Some);
    }
    // An unknown keyword, or a known one holding a non-schema value: check for external refs and
    // non-allowlisted `$schema` (fail closed), and drop if it still names a local `$ref` that
    // would dangle once definitions are inlined.
    if validate_and_charge_unknown_value(val, depth, budget)? {
        return Ok(None);
    }
    Ok(Some(val.clone()))
}

#[cfg(test)]
#[path = "sanitizer_tests.rs"]
mod tests;

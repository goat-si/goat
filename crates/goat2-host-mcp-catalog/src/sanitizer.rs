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

/// Errors returned by [`sanitize_mcp_schema`] and [`sanitize_mcp_schema_with_options`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaSanitizeError {
    InvalidSchemaRoot,
    ExternalRefRejected { field: &'static str, value: String },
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
        self.bytes = self.bytes.saturating_add(extra_bytes);
        if self.bytes > self.max_bytes {
            return Err(SchemaSanitizeError::ByteBudgetExceeded {
                max_bytes: self.max_bytes,
            });
        }
        Ok(())
    }

    fn charge_data_value(
        &mut self,
        value: &Value,
        depth: usize,
    ) -> Result<(), SchemaSanitizeError> {
        self.check_depth(depth)?;
        match value {
            Value::Null => self.charge_node(4),
            Value::Bool(b) => self.charge_node(if *b { 4 } else { 5 }),
            Value::Number(n) => self.charge_node(n.to_string().len()),
            Value::String(s) => self.charge_node(s.len().saturating_add(2)),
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
                    self.bytes = self.bytes.saturating_add(k.len().saturating_add(4));
                    if self.bytes > self.max_bytes {
                        return Err(SchemaSanitizeError::ByteBudgetExceeded {
                            max_bytes: self.max_bytes,
                        });
                    }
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

/// Compact canonical JSON string with recursively sorted object keys.
pub fn canonical_json_string(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = String::from("{");
            for (idx, k) in keys.into_iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(k.clone()).to_string());
                out.push(':');
                if let Some(v) = map.get(k) {
                    out.push_str(&canonical_json_string(v));
                }
            }
            out.push('}');
            out
        }
        Value::Array(items) => {
            let mut out = String::from("[");
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                out.push_str(&canonical_json_string(item));
            }
            out.push(']');
            out
        }
        other => other.to_string(),
    }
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

    // Post-flattening root validation: reject any remaining top-level combinator regardless of `type`.
    let Some(root_obj) = normalized.as_object_mut() else {
        return Err(SchemaSanitizeError::InvalidSchemaRoot);
    };
    for kw in ["oneOf", "anyOf", "allOf", "not"] {
        if root_obj.contains_key(kw) {
            return Err(SchemaSanitizeError::TopLevelCombinatorRejected { keyword: kw });
        }
    }
    if root_obj.get("type").is_none() && root_obj.contains_key("properties") {
        root_obj.insert("type".to_owned(), json!("object"));
    }
    if root_obj.get("type").and_then(Value::as_str) != Some("object") {
        return Err(SchemaSanitizeError::InvalidSchemaRoot);
    }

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

/// Keyword-aware recursive validator for schema nodes.
fn validate_schema_node(
    node: &Value,
    depth: usize,
    budget: &mut SchemaBudget,
) -> Result<(), SchemaSanitizeError> {
    budget.check_depth(depth)?;
    let Some(obj) = node.as_object() else {
        return budget.charge_data_value(node, depth);
    };
    budget.charge_node(2)?;
    for (k, v) in obj {
        budget.bytes = budget.bytes.saturating_add(k.len().saturating_add(4));
        if budget.bytes > budget.max_bytes {
            return Err(SchemaSanitizeError::ByteBudgetExceeded {
                max_bytes: budget.max_bytes,
            });
        }
        match k.as_str() {
            "$ref" => validate_local_ref("$ref", v)?,
            "$dynamicRef" => validate_local_ref("$dynamicRef", v)?,
            "$recursiveRef" => validate_local_ref("$recursiveRef", v)?,
            "$schema" => validate_schema_meta(v)?,
            key if DATA_KEYWORDS.contains(&key) => {
                budget.charge_data_value(v, depth + 1)?;
            }
            key if SCHEMA_MAP_KEYWORDS.contains(&key) => {
                if let Some(map) = v.as_object() {
                    budget.charge_node(2)?;
                    for (prop_name, child) in map {
                        budget.bytes = budget
                            .bytes
                            .saturating_add(prop_name.len().saturating_add(4));
                        if budget.bytes > budget.max_bytes {
                            return Err(SchemaSanitizeError::ByteBudgetExceeded {
                                max_bytes: budget.max_bytes,
                            });
                        }
                        validate_schema_node(child, depth + 1, budget)?;
                    }
                } else {
                    budget.charge_data_value(v, depth + 1)?;
                }
            }
            "dependencies" => {
                if let Some(map) = v.as_object() {
                    budget.charge_node(2)?;
                    for (dep_name, dep_val) in map {
                        budget.bytes = budget
                            .bytes
                            .saturating_add(dep_name.len().saturating_add(4));
                        if dep_val.is_object() || dep_val.is_boolean() {
                            validate_schema_node(dep_val, depth + 1, budget)?;
                        } else {
                            budget.charge_data_value(dep_val, depth + 1)?;
                        }
                    }
                } else {
                    budget.charge_data_value(v, depth + 1)?;
                }
            }
            key if SINGLE_SCHEMA_KEYWORDS.contains(&key) => {
                validate_schema_node(v, depth + 1, budget)?;
            }
            key if SCHEMA_ARRAY_KEYWORDS.contains(&key) => {
                if let Some(items) = v.as_array() {
                    budget.charge_node(2)?;
                    for item in items {
                        validate_schema_node(item, depth + 1, budget)?;
                    }
                } else {
                    budget.charge_data_value(v, depth + 1)?;
                }
            }
            _ => {
                budget.charge_data_value(v, depth + 1)?;
            }
        }
    }
    Ok(())
}

fn lookup_local_pointer<'a>(root: &'a Value, reference: &str) -> Option<&'a Value> {
    let pointer = reference.strip_prefix('#')?;
    if pointer.is_empty() {
        return Some(root);
    }
    root.pointer(pointer)
}

/// Keyword-aware, budget-bounded internal `$ref` expansion.
fn expand_schema_node(
    root: &Value,
    node: &Value,
    depth: usize,
    active: &mut Vec<String>,
    budget: &mut SchemaBudget,
) -> Result<Value, SchemaSanitizeError> {
    budget.check_depth(depth)?;
    let Some(obj) = node.as_object() else {
        budget.charge_data_value(node, depth)?;
        return Ok(node.clone());
    };

    if let Some(ref_str) = obj.get("$ref").and_then(Value::as_str) {
        let is_cycle = active.iter().any(|r| r == ref_str) || active.len() >= MAX_REF_HOPS;
        if is_cycle {
            let mut collapsed = Map::new();
            budget.charge_node(16)?;
            if let Some(target) = lookup_local_pointer(root, ref_str) {
                if let Some(kind) = target.get("type") {
                    collapsed.insert("type".to_owned(), kind.clone());
                } else if ref_str == "#" || target.get("properties").is_some() {
                    collapsed.insert("type".to_owned(), json!("object"));
                }
            } else if ref_str == "#" {
                collapsed.insert("type".to_owned(), json!("object"));
            }
            for (k, v) in obj {
                if k == "$ref" || k == "$dynamicRef" || k == "$recursiveRef" || k == "$schema" {
                    continue;
                }
                if !collapsed.contains_key(k) {
                    collapsed.insert(
                        k.clone(),
                        expand_schema_field(root, k, v, depth + 1, active, budget)?,
                    );
                }
            }
            return Ok(Value::Object(collapsed));
        }

        match lookup_local_pointer(root, ref_str) {
            Some(Value::Object(target_obj)) => {
                active.push(ref_str.to_owned());
                let mut merged = Map::new();
                budget.charge_node(2)?;
                for (k, v) in obj {
                    if k == "$ref"
                        || k == "$dynamicRef"
                        || k == "$recursiveRef"
                        || k == "$schema"
                        || k == "$defs"
                        || k == "definitions"
                    {
                        continue;
                    }
                    let expanded_v = expand_schema_field(root, k, v, depth + 1, active, budget)?;
                    merged.insert(k.clone(), expanded_v);
                }
                for (k, v) in target_obj {
                    if k == "$defs" || k == "definitions" || k == "$schema" {
                        continue;
                    }
                    if !merged.contains_key(k) {
                        let expanded_v =
                            expand_schema_field(root, k, v, depth + 1, active, budget)?;
                        merged.insert(k.clone(), expanded_v);
                    }
                }
                active.pop();
                return Ok(Value::Object(merged));
            }
            Some(Value::Bool(b)) => {
                budget.charge_node(5)?;
                return Ok(Value::Bool(*b));
            }
            _ => {
                let mut cleaned = Map::new();
                budget.charge_node(2)?;
                for (k, v) in obj {
                    if k == "$ref"
                        || k == "$dynamicRef"
                        || k == "$recursiveRef"
                        || k == "$schema"
                        || k == "$defs"
                        || k == "definitions"
                    {
                        continue;
                    }
                    cleaned.insert(
                        k.clone(),
                        expand_schema_field(root, k, v, depth + 1, active, budget)?,
                    );
                }
                return Ok(Value::Object(cleaned));
            }
        }
    }

    let mut out = Map::with_capacity(obj.len());
    budget.charge_node(2)?;
    for (k, v) in obj {
        if k == "$defs"
            || k == "definitions"
            || k == "$schema"
            || k == "$dynamicRef"
            || k == "$recursiveRef"
        {
            continue;
        }
        let expanded_v = expand_schema_field(root, k, v, depth + 1, active, budget)?;
        out.insert(k.clone(), expanded_v);
    }
    Ok(Value::Object(out))
}

fn expand_schema_field(
    root: &Value,
    key: &str,
    val: &Value,
    depth: usize,
    active: &mut Vec<String>,
    budget: &mut SchemaBudget,
) -> Result<Value, SchemaSanitizeError> {
    budget.check_depth(depth)?;
    budget.bytes = budget.bytes.saturating_add(key.len().saturating_add(4));
    if budget.bytes > budget.max_bytes {
        return Err(SchemaSanitizeError::ByteBudgetExceeded {
            max_bytes: budget.max_bytes,
        });
    }
    if DATA_KEYWORDS.contains(&key) {
        budget.charge_data_value(val, depth)?;
        return Ok(val.clone());
    }
    if SCHEMA_MAP_KEYWORDS.contains(&key)
        && let Some(map) = val.as_object()
    {
        budget.charge_node(2)?;
        let mut out = Map::with_capacity(map.len());
        for (prop_name, child) in map {
            budget.bytes = budget
                .bytes
                .saturating_add(prop_name.len().saturating_add(4));
            if budget.bytes > budget.max_bytes {
                return Err(SchemaSanitizeError::ByteBudgetExceeded {
                    max_bytes: budget.max_bytes,
                });
            }
            out.insert(
                prop_name.clone(),
                expand_schema_node(root, child, depth + 1, active, budget)?,
            );
        }
        return Ok(Value::Object(out));
    }
    if key == "dependencies"
        && let Some(map) = val.as_object()
    {
        budget.charge_node(2)?;
        let mut out = Map::with_capacity(map.len());
        for (dep_name, dep_val) in map {
            if dep_val.is_object() || dep_val.is_boolean() {
                out.insert(
                    dep_name.clone(),
                    expand_schema_node(root, dep_val, depth + 1, active, budget)?,
                );
            } else {
                budget.charge_data_value(dep_val, depth + 1)?;
                out.insert(dep_name.clone(), dep_val.clone());
            }
        }
        return Ok(Value::Object(out));
    }
    if SINGLE_SCHEMA_KEYWORDS.contains(&key) {
        return expand_schema_node(root, val, depth, active, budget);
    }
    if SCHEMA_ARRAY_KEYWORDS.contains(&key)
        && let Some(items) = val.as_array()
    {
        budget.charge_node(2)?;
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            out.push(expand_schema_node(root, item, depth + 1, active, budget)?);
        }
        return Ok(Value::Array(out));
    }
    budget.charge_data_value(val, depth)?;
    Ok(val.clone())
}

#[cfg(test)]
#[path = "sanitizer_tests.rs"]
mod tests;

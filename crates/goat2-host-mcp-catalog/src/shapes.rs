//! Argument shapes for goat_describe and goat_call errors (docs/lanes/MCP-T3.md S3): the one-line
//! signature names only top-level keys, so path detail adds each structured argument's shape, and a
//! decode error names the first argument that does not fit and the shape it needs (GOAT 1 renders
//! nested fields on path detail, `packages/contracts/src/agentSurface/signature.ts:105-141`).
//!
//! Local `$ref`s (`#/$defs/X`, `#/definitions/X`) are followed against the schema's root with a cycle
//! guard, so a recursive schema renders and checks without looping. An `invalid_params` error
//! also carries [compact_schema] (the input schema without prose, bounded) and the misfit's
//! allowed values ([Misfit::allowed_values], JSON literals kept), so an agent fixes the call in one
//! retry without a goat_describe round trip.

use serde_json::{Map, Value, json};

/// How deep [shape] spells nested objects before it writes `{..}`.
const DEPTH: usize = 2;
/// Enum values shown before `|..`.
const ENUM_SHOWN: usize = 8;
/// Nested `$ref` hops followed before a reference counts as a cycle.
const REF_DEPTH: usize = 8;
/// Allowed values an error lists at most.
pub const ALLOWED_SHOWN: usize = 32;
/// Bytes the compact input schema of an `invalid_params` error may take.
pub const COMPACT_SCHEMA_BUDGET: usize = 1_500;
/// Maximum byte size for compressed `InvalidParams` self-correction schema hints (`8 KiB`).
pub const INVALID_PARAMS_SCHEMA_HINT_MAX_BYTES: usize = 8 * 1024;

/// Compressed `InvalidParams` schema hint bounded to at most `8 KiB` (or caller budget).
#[derive(Debug, Clone, PartialEq)]
pub struct InvalidParamsSchemaHint {
    pub schema: Value,
    pub truncated: bool,
    pub byte_len: usize,
}

/// Builds a compressed, deterministically sorted `<= 8 KiB` `inputSchema` hint for
/// `InvalidParams` self-correction after running bounded `$ref`/security normalization.
pub fn invalid_params_schema_hint(schema: &Value) -> Option<InvalidParamsSchemaHint> {
    invalid_params_schema_hint_with_budget(schema, INVALID_PARAMS_SCHEMA_HINT_MAX_BYTES)
}

/// Builds a compressed `inputSchema` hint bounded to `max_bytes`.
///
/// Runs the bounded `$ref`/security pre-pass (`MAX_SCHEMA_DEPTH`, `MAX_SCHEMA_NODES`,
/// `MAX_SCHEMA_BYTES`, external `$ref`/`$schema` rejection) before compacting so untrusted DAG
/// schemas cannot exhaust memory. Keys are sorted deterministically, and if even the top-level
/// property map exceeds `max_bytes`, top-level properties are truncated deterministically to fit.
pub fn invalid_params_schema_hint_with_budget(
    schema: &Value,
    max_bytes: usize,
) -> Option<InvalidParamsSchemaHint> {
    if max_bytes < 17 {
        return None;
    }
    let normalized = crate::sanitizer::normalize_bounded_schema_for_hint(
        schema,
        crate::sanitizer::SchemaSanitizeOptions::default(),
    )
    .ok()?;
    if let Some((compact, truncated)) = compact_schema(&normalized, max_bytes) {
        let sorted = crate::sanitizer::sort_json_keys(compact);
        let byte_len = sorted.to_string().len();
        if byte_len <= max_bytes {
            return Some(InvalidParamsSchemaHint {
                schema: sorted,
                truncated,
                byte_len,
            });
        }
    }

    // Fallback: deterministically pack as many top-level property keys as fit within `max_bytes`.
    let required: Vec<Value> = normalized
        .get("required")
        .and_then(Value::as_array)
        .map(|arr| {
            let mut reqs: Vec<String> = arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            reqs.sort();
            reqs.dedup();
            reqs.into_iter().map(Value::String).collect()
        })
        .unwrap_or_default();
    let mut prop_keys: Vec<String> = normalized
        .get("properties")
        .and_then(Value::as_object)
        .map(|props| props.keys().cloned().collect())
        .unwrap_or_default();
    prop_keys.sort();

    let mut kept_props = Map::new();
    let build = |props: &Map<String, Value>, include_required: bool| -> Value {
        let mut root = Map::new();
        root.insert("properties".to_owned(), Value::Object(props.clone()));
        if include_required && !required.is_empty() {
            root.insert("required".to_owned(), Value::Array(required.clone()));
        }
        root.insert("type".to_owned(), json!("object"));
        crate::sanitizer::sort_json_keys(Value::Object(root))
    };

    let include_req = build(&kept_props, true).to_string().len() <= max_bytes;
    for key in prop_keys {
        kept_props.insert(key.clone(), json!({}));
        let candidate = build(&kept_props, include_req);
        if candidate.to_string().len() > max_bytes {
            kept_props.remove(&key);
            break;
        }
    }
    let final_schema = build(&kept_props, include_req);
    let byte_len = final_schema.to_string().len();
    if byte_len <= max_bytes {
        return Some(InvalidParamsSchemaHint {
            schema: final_schema,
            truncated: true,
            byte_len,
        });
    }
    let bare = json!({"type": "object"});
    let bare_len = bare.to_string().len();
    (bare_len <= max_bytes).then_some(InvalidParamsSchemaHint {
        schema: bare,
        truncated: true,
        byte_len: bare_len,
    })
}
/// Nesting [compact_schema] starts from before it gives up depth to fit its budget.
const COMPACT_DEPTH: usize = 4;
/// Keywords [compact_schema] keeps besides the structural ones.
const COMPACT_BOUNDS: [&str; 6] = [
    "minimum",
    "maximum",
    "minLength",
    "maxLength",
    "minItems",
    "maxItems",
];

/// The root a schema's local references resolve against and the references being followed.
struct Ctx<'a> {
    root: &'a Value,
    active: Vec<&'a str>,
    /// Checking data may enter a reference again (the data is finite and [REF_DEPTH] bounds
    /// it); rendering a schema may not (it would never end).
    revisit: bool,
}

impl<'a> Ctx<'a> {
    fn new(root: &'a Value) -> Self {
        Self {
            root,
            active: Vec::new(),
            revisit: false,
        }
    }
}

/// The definition a local reference names: a JSON pointer below the root.
fn lookup<'a>(root: &'a Value, reference: &str) -> Option<&'a Value> {
    let pointer = reference.strip_prefix('#')?;
    if pointer.is_empty() {
        return Some(root);
    }
    root.pointer(pointer)
}

/// Follow `schema`'s reference: Ok(target) to descend into (the caller pops it from
/// `ctx.active` when done), Err(reference) for a cycle, a reference too deep or one that does not
/// resolve; Ok(schema) itself when it has no reference.
fn follow<'a>(ctx: &mut Ctx<'a>, schema: &'a Value) -> Result<(&'a Value, bool), &'a str> {
    let Some(reference) = schema.get("$ref").and_then(Value::as_str) else {
        return Ok((schema, false));
    };
    if (!ctx.revisit && ctx.active.contains(&reference)) || ctx.active.len() >= REF_DEPTH {
        return Err(reference);
    }
    let target = lookup(ctx.root, reference).ok_or(reference)?;
    ctx.active.push(reference);
    Ok((target, true))
}

/// The last segment of a reference, for a cycle marker: `#/$defs/Node` -> `Node`.
fn ref_name(reference: &str) -> &str {
    reference.rsplit('/').next().unwrap_or(reference)
}

/// A compact shape of a JSON Schema: `{a, b?, c: [{id, value}]}`, `[string]`, `"x"|"y"`, `string|boolean`.
pub fn shape(schema: &Value) -> String {
    shape_at(&mut Ctx::new(schema), schema, 0)
}

fn shape_at<'a>(ctx: &mut Ctx<'a>, schema: &'a Value, depth: usize) -> String {
    let (schema, pushed) = match follow(ctx, schema) {
        Ok(found) => found,
        Err(reference) => return format!("{}{{..}}", ref_name(reference)),
    };
    let shape = shape_of(ctx, schema, depth);
    if pushed {
        ctx.active.pop();
    }
    shape
}

fn shape_of<'a>(ctx: &mut Ctx<'a>, schema: &'a Value, depth: usize) -> String {
    if let Some(constant) = schema.get("const") {
        return constant.to_string();
    }
    if let Some(values) = schema["enum"].as_array() {
        let mut shown: Vec<String> = values
            .iter()
            .take(ENUM_SHOWN)
            .map(Value::to_string)
            .collect();
        if values.len() > ENUM_SHOWN {
            shown.push("..".into());
        }
        return shown.join("|");
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(branches) = schema[key].as_array() {
            let typed = schema.get("type").is_some() || schema.get("properties").is_some();
            if !typed {
                let parts: Vec<String> = branches.iter().map(|b| shape_at(ctx, b, depth)).collect();
                return parts.join(" | ");
            }
        }
    }
    match &schema["type"] {
        Value::String(t) if t == "array" => format!("[{}]", shape_at(ctx, &schema["items"], depth)),
        Value::String(t) if t == "object" || schema.get("properties").is_some() => {
            object_shape(ctx, schema, depth)
        }
        Value::String(t) => t.clone(),
        Value::Array(types) => {
            let names: Vec<&str> = types.iter().filter_map(Value::as_str).collect();
            names.join("|")
        }
        _ if schema.get("properties").is_some() => object_shape(ctx, schema, depth),
        _ => "any".into(),
    }
}

fn object_shape<'a>(ctx: &mut Ctx<'a>, schema: &'a Value, depth: usize) -> String {
    let Some(props) = schema["properties"].as_object() else {
        return match &schema["additionalProperties"] {
            Value::Object(_) => format!(
                "{{id: {}}}",
                shape_at(ctx, &schema["additionalProperties"], depth + 1)
            ),
            _ => "{..}".into(),
        };
    };
    if depth >= DEPTH {
        return "{..}".into();
    }
    let required = required(schema);
    let fields: Vec<String> = props
        .iter()
        .map(|(key, prop)| {
            let optional = if required.contains(&key.as_str()) {
                ""
            } else {
                "?"
            };
            if structured(prop) {
                format!("{key}{optional}: {}", shape_at(ctx, prop, depth + 1))
            } else {
                format!("{key}{optional}")
            }
        })
        .collect();
    format!("{{{}}}", fields.join(", "))
}

fn required(schema: &Value) -> Vec<&str> {
    schema["required"]
        .as_array()
        .map_or_else(Vec::new, |r| r.iter().filter_map(Value::as_str).collect())
}

/// An argument worth spelling out: an object, array, enum, union or reference.
fn structured(schema: &Value) -> bool {
    matches!(schema["type"].as_str(), Some("object" | "array"))
        || ["properties", "enum", "oneOf", "anyOf", "$ref"]
            .iter()
            .any(|k| schema.get(*k).is_some())
}

/// `{argument: shape}` for an entry's structured arguments, for path detail; None when it has none.
pub fn argument_shapes(entry: &Value) -> Option<Value> {
    let root = &entry["inputSchema"];
    let props = root["properties"].as_object()?;
    let shapes: Map<String, Value> = props
        .iter()
        .filter(|(_, prop)| structured(prop))
        .map(|(key, prop)| (key.clone(), json!(shape_at(&mut Ctx::new(root), prop, 0))))
        .collect();
    (!shapes.is_empty()).then_some(Value::Object(shapes))
}

/// The first argument that does not fit a schema.
#[derive(Debug, Clone, PartialEq)]
pub struct Misfit {
    /// A dotted path, `[i]` for array items, `args` for an unknown key (never echoed).
    pub argument: String,
    /// What the argument needs: missing, unknown, or the shape of the expected value.
    pub expected_shape: String,
    /// The values the argument may take when its schema is an enum, a const or a union of them
    /// (at most [ALLOWED_SHOWN], JSON literals as they are: numbers stay numbers).
    pub allowed_values: Option<Vec<Value>>,
}

/// The first argument in `args` that does not fit `schema` (a dotted path, `[i]` for array items)
/// and what it needs: missing, unknown (the key is not echoed), or the shape of the expected value.
pub fn misfit(schema: &Value, args: &Value) -> Option<(String, String)> {
    misfit_detail(schema, args).map(|m| (m.argument, m.expected_shape))
}

/// [misfit] with the allowed values of the argument that does not fit.
pub fn misfit_detail(schema: &Value, args: &Value) -> Option<Misfit> {
    let mut ctx = Ctx::new(schema);
    ctx.revisit = true;
    misfit_at(&mut ctx, schema, args, "")
}

fn misfit_at<'a>(
    ctx: &mut Ctx<'a>,
    schema: &'a Value,
    value: &Value,
    path: &str,
) -> Option<Misfit> {
    // A cycle or a reference that does not resolve cannot be judged here: the decoder decides.
    let (schema, pushed) = follow(ctx, schema).ok()?;
    let found = misfit_of(ctx, schema, value, path);
    if pushed {
        ctx.active.pop();
    }
    found
}

fn misfit_of<'a>(
    ctx: &mut Ctx<'a>,
    schema: &'a Value,
    value: &Value,
    path: &str,
) -> Option<Misfit> {
    let join = |key: &str| {
        if path.is_empty() {
            key.to_owned()
        } else {
            format!("{path}.{key}")
        }
    };
    let here = |ctx: &mut Ctx<'a>, argument: String| Misfit {
        argument,
        expected_shape: shape_of(ctx, schema, 0),
        allowed_values: allowed(ctx, schema),
    };
    // anyOf: at least one branch fits; oneOf: exactly one does.
    for (key, exactly_one) in [("anyOf", false), ("oneOf", true)] {
        if let Some(branches) = schema[key].as_array() {
            let fitting = branches
                .iter()
                .filter(|b| misfit_at(ctx, b, value, path).is_none())
                .count();
            if fitting == 0 || (exactly_one && fitting > 1) {
                return Some(here(ctx, path.to_owned()));
            }
        }
    }
    let in_enum = schema["enum"]
        .as_array()
        .is_none_or(|values| values.contains(value));
    if !in_enum || schema.get("const").is_some_and(|c| c != value) || !fits_type(schema, value) {
        return Some(here(ctx, path.to_owned()));
    }
    if let Some(obj) = value.as_object() {
        for key in required(schema) {
            if !obj.contains_key(key) {
                let prop = &schema["properties"][key];
                return Some(Misfit {
                    argument: join(key),
                    expected_shape: format!("missing; {}", shape_at(ctx, prop, 0)),
                    allowed_values: allowed(ctx, prop),
                });
            }
        }
    }
    if let (Some(obj), Some(props)) = (value.as_object(), schema["properties"].as_object()) {
        for (key, item) in obj {
            match props.get(key) {
                Some(prop) => {
                    if let Some(found) = misfit_at(ctx, prop, item, &join(key)) {
                        return Some(found);
                    }
                }
                None if schema["additionalProperties"] == json!(false) => {
                    let known: Vec<&str> = props.keys().map(String::as_str).collect();
                    // The unknown key itself is never echoed: a caller's key may hold anything.
                    let at = if path.is_empty() { "args" } else { path };
                    return Some(Misfit {
                        argument: at.to_owned(),
                        expected_shape: format!(
                            "an unknown argument; expected only {}",
                            known.join(", ")
                        ),
                        allowed_values: None,
                    });
                }
                None => {}
            }
        }
    }
    if let (Some(items), Some(item_schema)) = (value.as_array(), schema.get("items")) {
        for (i, item) in items.iter().enumerate() {
            if let Some(found) = misfit_at(ctx, item_schema, item, &format!("{path}[{i}]")) {
                return Some(found);
            }
        }
    }
    None
}

/// The values a schema allows when it is an enum, a const or a union whose every branch is one.
fn allowed<'a>(ctx: &mut Ctx<'a>, schema: &'a Value) -> Option<Vec<Value>> {
    let (schema, pushed) = follow(ctx, schema).ok()?;
    let values = if let Some(constant) = schema.get("const") {
        Some(vec![constant.clone()])
    } else if let Some(values) = schema["enum"].as_array() {
        Some(values.clone())
    } else {
        ["oneOf", "anyOf"].iter().find_map(|key| {
            let branches = schema[*key].as_array()?;
            let mut all = Vec::new();
            for branch in branches {
                all.extend(allowed(ctx, branch)?);
            }
            Some(all)
        })
    };
    if pushed {
        ctx.active.pop();
    }
    values.map(|mut values| {
        values.dedup();
        values.truncate(ALLOWED_SHOWN);
        values
    })
}

fn fits_type(schema: &Value, value: &Value) -> bool {
    let one = |t: &str| match t {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "null" => value.is_null(),
        _ => true,
    };
    match &schema["type"] {
        Value::String(t) => one(t),
        Value::Array(types) => types.iter().filter_map(Value::as_str).any(one),
        _ => true,
    }
}

/// An entry's input schema as an `invalid_params` error carries it: structure only (types,
/// required keys, enums and consts, items, unions, closed objects and numeric/length bounds;
/// descriptions, titles, examples and patterns dropped), local references inlined (a recursive one
/// stays a `$ref` marker), at most `budget` bytes of JSON. Nesting is given up level by level until it
/// fits, then only the top-level keys are kept. The flag says something was left out; None when
/// not even the top-level keys fit.
pub fn compact_schema(schema: &Value, budget: usize) -> Option<(Value, bool)> {
    for depth in (1..=COMPACT_DEPTH).rev() {
        let mut cut = false;
        let compact = compact_at(&mut Ctx::new(schema), schema, 0, depth, &mut cut);
        if compact.to_string().len() <= budget {
            return Some((compact, cut));
        }
    }
    let keys: Map<String, Value> = schema["properties"]
        .as_object()?
        .keys()
        .map(|key| (key.clone(), json!({})))
        .collect();
    let mut top = json!({"type": "object", "properties": keys});
    if let Some(required) = schema.get("required") {
        top["required"] = required.clone();
    }
    (top.to_string().len() <= budget).then_some((top, true))
}

fn compact_at<'a>(
    ctx: &mut Ctx<'a>,
    schema: &'a Value,
    depth: usize,
    max: usize,
    cut: &mut bool,
) -> Value {
    let (schema, pushed) = match follow(ctx, schema) {
        Ok(found) => found,
        Err(reference) => {
            *cut = true;
            return json!({"$ref": reference});
        }
    };
    let mut out = Map::new();
    if let Some(kind) = schema.get("type") {
        out.insert("type".into(), kind.clone());
    }
    if let Some(constant) = schema.get("const") {
        out.insert("const".into(), constant.clone());
    }
    if let Some(values) = schema["enum"].as_array() {
        if values.len() > ALLOWED_SHOWN {
            *cut = true;
        }
        out.insert(
            "enum".into(),
            Value::Array(values.iter().take(ALLOWED_SHOWN).cloned().collect()),
        );
    }
    for bound in COMPACT_BOUNDS {
        if let Some(value) = schema.get(bound) {
            out.insert(bound.into(), value.clone());
        }
    }
    let nested = [
        "properties",
        "items",
        "oneOf",
        "anyOf",
        "additionalProperties",
    ]
    .iter()
    .any(|key| {
        schema
            .get(*key)
            .is_some_and(|v| v.is_object() || v.is_array())
    });
    if nested && depth >= max {
        *cut = true;
        if !out.contains_key("type") && schema.get("properties").is_some() {
            out.insert("type".into(), json!("object"));
        }
    } else {
        if let Some(props) = schema["properties"].as_object() {
            let props: Map<String, Value> = props
                .iter()
                .map(|(key, prop)| (key.clone(), compact_at(ctx, prop, depth + 1, max, cut)))
                .collect();
            out.insert("properties".into(), Value::Object(props));
        }
        if let Some(required) = schema.get("required") {
            out.insert("required".into(), required.clone());
        }
        match &schema["additionalProperties"] {
            Value::Bool(false) => {
                out.insert("additionalProperties".into(), json!(false));
            }
            extra @ Value::Object(_) => {
                let extra = compact_at(ctx, extra, depth + 1, max, cut);
                out.insert("additionalProperties".into(), extra);
            }
            _ => {}
        }
        if let Some(items) = schema.get("items").filter(|items| items.is_object()) {
            out.insert("items".into(), compact_at(ctx, items, depth + 1, max, cut));
        }
        for key in ["oneOf", "anyOf"] {
            if let Some(branches) = schema[key].as_array() {
                let branches: Vec<Value> = branches
                    .iter()
                    .map(|branch| compact_at(ctx, branch, depth + 1, max, cut))
                    .collect();
                out.insert(key.into(), Value::Array(branches));
            }
        }
    }
    if pushed {
        ctx.active.pop();
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{entry, registry};

    #[test]
    fn launch_and_task_shapes_spell_the_model_choice() {
        let launch = argument_shapes(entry("thread.launch").unwrap()).unwrap();
        let selection = launch["modelSelection"].as_str().unwrap();
        assert!(
            selection.contains("instanceId") && selection.contains("options?: [{id, value}]"),
            "{selection}"
        );
        let task = argument_shapes(entry("task.create").unwrap()).unwrap();
        let target = task["target"].as_str().unwrap();
        assert!(
            target.contains("providerInstanceId?")
                && target.contains("[{id, value}] | {id: string|boolean}"),
            "{target}"
        );
    }

    #[test]
    fn misfit_names_the_argument_and_the_shape_it_needs() {
        let schema = &entry("thread.launch").unwrap()["inputSchema"];
        let options = |options: Value| json!({"title": "t", "modelSelection": {"instanceId": "codex", "model": "m", "options": options}});
        for fits in [
            json!({"reasoningEffort": "xhigh"}),
            json!([{"id": "reasoningEffort", "value": "xhigh"}]),
        ] {
            assert_eq!(misfit(schema, &options(fits)), None);
        }
        let (arg, want) = misfit(schema, &options(json!("high"))).unwrap();
        assert_eq!(arg, "modelSelection.options");
        assert_eq!(want, "[{id, value}] | {id: string|boolean}");
        let unknown = json!({"title": "t", "SECRET_KEY_CANARY": 1});
        let (arg, want) = misfit(schema, &unknown).unwrap();
        assert_eq!(arg, "args");
        assert!(
            want.starts_with("an unknown argument") && !want.contains("CANARY"),
            "{want}"
        );
        assert_eq!(misfit(schema, &json!({"title": "t"})), None);
        let missing = misfit(schema, &json!({})).unwrap();
        assert_eq!(missing.0, "title");
        // modelSelection needs a model or a driver (an anyOf of required keys); the account may be left out.
        let nothing = json!({"title": "t", "modelSelection": {"options": []}});
        let (arg, want) = misfit(schema, &nothing).unwrap();
        assert_eq!(arg, "modelSelection");
        assert!(
            want.contains("instanceId") && want.contains("driver"),
            "{want}"
        );
        let by_driver = json!({"title": "t", "modelSelection": {"driver": "codex"}});
        assert_eq!(misfit(schema, &by_driver), None);
        let alias =
            json!({"title": "t", "modelSelection": {"providerInstanceId": "codex", "model": "m"}});
        assert_eq!(misfit(schema, &alias), None);
    }

    #[test]
    fn every_catalog_example_fits_its_own_schema() {
        let mut misfits = Vec::new();
        for e in registry() {
            for example in e["examples"].as_array().into_iter().flatten() {
                if let Some((arg, want)) = misfit(&e["inputSchema"], &example["args"]) {
                    misfits.push(format!(
                        "{} {}: {arg} -> {want}",
                        e["path"], example["title"]
                    ));
                }
            }
        }
        assert!(
            misfits.is_empty(),
            "examples that do not fit their schema:\n{}",
            misfits.join("\n")
        );
    }

    fn tree_schema() -> Value {
        json!({
            "type": "object",
            "$defs": {"Node": {"type": "object", "properties": {
                "name": {"type": "string"},
                "level": {"enum": [1, 2, 3]},
                "next": {"$ref": "#/$defs/Node"}
            }, "required": ["name"]}},
            "properties": {"tree": {"$ref": "#/$defs/Node"}},
            "required": ["tree"]
        })
    }

    #[test]
    fn recursive_refs_render_and_check_without_looping() {
        let schema = tree_schema();
        let shapes = argument_shapes(&json!({"inputSchema": schema})).unwrap();
        let tree = shapes["tree"].as_str().unwrap();
        // Field order follows serde_json's map order, which depends on its features.
        let mut fields: Vec<&str> = tree
            .strip_prefix('{')
            .and_then(|t| t.strip_suffix('}'))
            .unwrap()
            .split(", ")
            .collect();
        fields.sort_unstable();
        assert_eq!(
            fields,
            ["level?: 1|2|3", "name", "next?: Node{..}"],
            "{tree}"
        );
        assert_eq!(
            misfit(
                &schema,
                &json!({"tree": {"name": "a", "next": {"name": 1}}})
            ),
            Some(("tree.next.name".into(), "string".into()))
        );
        assert_eq!(
            misfit(
                &schema,
                &json!({"tree": {"name": "a", "next": {"name": "b", "next": {"name": "c"}}}})
            ),
            None
        );
    }

    #[test]
    fn a_misfit_lists_the_allowed_values_as_json_literals() {
        let schema = tree_schema();
        let found = misfit_detail(&schema, &json!({"tree": {"name": "a", "level": 7}})).unwrap();
        assert_eq!(found.argument, "tree.level");
        assert_eq!(found.expected_shape, "1|2|3");
        assert_eq!(
            found.allowed_values,
            Some(vec![json!(1), json!(2), json!(3)])
        );

        let union = json!({"type": "object", "properties": {"mode": {"oneOf": [
            {"const": "steer"}, {"const": true}, {"enum": [null, 2.5]}
        ]}}});
        let found = misfit_detail(&union, &json!({"mode": "queue"})).unwrap();
        assert_eq!(
            found.allowed_values,
            Some(vec![json!("steer"), json!(true), json!(null), json!(2.5)])
        );
        let missing = misfit_detail(
            &json!({"type": "object", "required": ["kind"], "properties": {"kind": {"enum": ["a", "b"]}}}),
            &json!({}),
        )
        .unwrap();
        assert_eq!(missing.argument, "kind");
        assert_eq!(missing.allowed_values, Some(vec![json!("a"), json!("b")]));
        let free = misfit_detail(&tree_schema(), &json!({"tree": {"name": 1}})).unwrap();
        assert_eq!(
            free.allowed_values, None,
            "a plain string has no value list"
        );
    }

    #[test]
    fn compact_schemas_drop_prose_inline_refs_and_fit_their_budget() {
        let schema = json!({
            "type": "object",
            "description": "long prose an agent does not need to fix a call",
            "properties": {
                "tree": {"$ref": "#/$defs/Node", "description": "more prose"},
                "count": {"type": "integer", "minimum": 1, "examples": [3]}
            },
            "required": ["tree"],
            "additionalProperties": false,
            "$defs": {"Node": {"type": "object", "title": "Node", "properties": {
                "name": {"type": "string", "pattern": "^[a-z]+$"},
                "next": {"$ref": "#/$defs/Node"}
            }}}
        });
        let (compact, cut) = compact_schema(&schema, COMPACT_SCHEMA_BUDGET).unwrap();
        let text = compact.to_string();
        for prose in ["description", "examples", "title", "pattern"] {
            assert!(!text.contains(prose), "{prose} kept: {text}");
        }
        assert!(compact.get("$defs").is_none(), "{text}");
        assert_eq!(
            compact["properties"]["tree"]["properties"]["name"]["type"],
            "string"
        );
        assert_eq!(
            compact["properties"]["tree"]["properties"]["next"],
            json!({"$ref": "#/$defs/Node"}),
            "a recursive reference stays a marker"
        );
        assert_eq!(compact["properties"]["count"]["minimum"], 1);
        assert_eq!(compact["additionalProperties"], false);
        assert_eq!(compact["required"], json!(["tree"]));
        assert!(cut, "the recursion was cut");

        // Every catalog entry's compact schema fits the budget or is left out.
        for e in crate::registry() {
            if let Some((compact, _)) = compact_schema(&e["inputSchema"], COMPACT_SCHEMA_BUDGET) {
                assert!(
                    compact.to_string().len() <= COMPACT_SCHEMA_BUDGET,
                    "{}",
                    e["path"]
                );
            }
        }
        // A tight budget gives up depth, then keeps the top-level keys only.
        let (shallow, cut) = compact_schema(&schema, 120).unwrap();
        assert!(cut && shallow.to_string().len() <= 120, "{shallow}");
        assert_eq!(compact_schema(&schema, 10), None);
    }
}

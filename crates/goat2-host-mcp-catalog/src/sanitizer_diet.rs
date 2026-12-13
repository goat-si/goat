//! MCP schema diet and combinator flattening (split from `sanitizer.rs`).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use super::{
    SCHEMA_ARRAY_KEYWORDS, SINGLE_SCHEMA_KEYWORDS, SchemaSanitizeError, SchemaSanitizeOptions,
    canonical_json_string,
};

const JS_MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;
const JS_MIN_SAFE_INTEGER: i64 = -9_007_199_254_740_991;

fn is_js_safe_int_bound(v: &Value) -> bool {
    let Some(num) = v.as_number() else {
        return false;
    };
    if let Some(i) = num.as_i64() {
        return i == JS_MAX_SAFE_INTEGER || i == JS_MIN_SAFE_INTEGER;
    }
    if let Some(u) = num.as_u64() {
        return u == JS_MAX_SAFE_INTEGER as u64;
    }
    if let Some(f) = num.as_f64() {
        return f == (JS_MAX_SAFE_INTEGER as f64) || f == (JS_MIN_SAFE_INTEGER as f64);
    }
    false
}

fn is_pure_null_schema(schema: &Value) -> bool {
    let Some(obj) = schema.as_object() else {
        return false;
    };
    if obj.get("type").and_then(Value::as_str) == Some("null") {
        return true;
    }
    if obj.get("const").is_some_and(Value::is_null) {
        return true;
    }
    if let Some(arr) = obj.get("enum").and_then(Value::as_array) {
        return arr.len() == 1 && arr[0].is_null();
    }
    false
}

fn is_structured_branch(schema: &Value) -> bool {
    let Some(obj) = schema.as_object() else {
        return false;
    };
    matches!(
        obj.get("type").and_then(Value::as_str),
        Some("object" | "array")
    ) || obj.contains_key("properties")
        || obj.contains_key("items")
}

fn is_application_json_string_fallback(schema: &Value) -> bool {
    let Some(obj) = schema.as_object() else {
        return false;
    };
    if obj.get("type").and_then(Value::as_str) != Some("string") {
        return false;
    }
    ["contentMediaType", "mediaType", "format"]
        .iter()
        .any(|key| {
            obj.get(*key)
                .and_then(Value::as_str)
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json"))
        })
}

fn infer_primitive_type_from_enum(values: &[Value]) -> Option<&'static str> {
    if values.is_empty() {
        return None;
    }
    if values.iter().all(Value::is_boolean) {
        return Some("boolean");
    }
    if values.iter().all(|v| v.is_i64() || v.is_u64()) {
        return Some("integer");
    }
    if values.iter().all(Value::is_number) {
        return Some("number");
    }
    if values.iter().all(Value::is_string) {
        return Some("string");
    }
    None
}

fn is_redundant_boolean_enum(values: &[Value]) -> bool {
    values.len() == 2
        && values.iter().any(|v| v == &Value::Bool(true))
        && values.iter().any(|v| v == &Value::Bool(false))
}

/// Moves the one branch left in a union onto its parent. The branch's keywords win, except that
/// `properties` and `required` are merged with the parent's own (the parent's definitions stay).
fn unwrap_single_branch(parent: &mut Map<String, Value>, branch: Value) {
    let Value::Object(b_obj) = branch else {
        return;
    };
    for (key, value) in b_obj {
        let mergeable = matches!(
            (key.as_str(), parent.get(&key), &value),
            ("properties", Some(Value::Object(_)), Value::Object(_))
                | ("required", Some(Value::Array(_)), Value::Array(_))
        );
        if !mergeable {
            parent.insert(key, value);
            continue;
        }
        match (parent.get_mut(&key), value) {
            (Some(Value::Object(own)), Value::Object(theirs)) => {
                for (name, prop) in theirs {
                    own.entry(name).or_insert(prop);
                }
            }
            (Some(Value::Array(own)), Value::Array(theirs)) => {
                for name in theirs {
                    if !own.contains(&name) {
                        own.push(name);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Keys a union branch may carry and still merge into one object without losing a constraint.
const MERGEABLE_BRANCH_KEYS: &[&str] = &[
    "type",
    "properties",
    "required",
    "additionalProperties",
    "description",
    "title",
];

/// Root keywords an MCP `inputSchema` may not keep (checked in this order).
const ROOT_COMBINATORS: [&str; 4] = ["oneOf", "anyOf", "allOf", "not"];

/// A union branch that is a plain object: typed (or implied) `object`, open or closed by a boolean,
/// and carrying only [`MERGEABLE_BRANCH_KEYS`].
fn plain_object_branch(branch: &Value) -> Option<&Map<String, Value>> {
    let obj = branch.as_object()?;
    let is_object = match obj.get("type") {
        Some(kind) => kind.as_str() == Some("object"),
        None => obj.contains_key("properties"),
    };
    let boolean_closure = matches!(obj.get("additionalProperties"), None | Some(Value::Bool(_)));
    let only_mergeable = obj
        .keys()
        .all(|k| MERGEABLE_BRANCH_KEYS.contains(&k.as_str()));
    (is_object && boolean_closure && only_mergeable).then_some(obj)
}

/// An object (or untyped) schema node, the only kind that can take a merged object shape.
fn is_object_node(obj: &Map<String, Value>) -> bool {
    obj.get("type")
        .is_none_or(|kind| kind.as_str() == Some("object"))
}

fn is_closed(obj: &Map<String, Value>) -> bool {
    obj.get("additionalProperties") == Some(&Value::Bool(false))
}

fn properties_of(obj: &Map<String, Value>) -> Option<&Map<String, Value>> {
    obj.get("properties").and_then(Value::as_object)
}

fn required_of(obj: &Map<String, Value>) -> BTreeSet<String> {
    obj.get("required")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn extract_single_string_tag(prop: &Value) -> Option<String> {
    let obj = prop.as_object()?;
    if let Some(s) = obj.get("const").and_then(Value::as_str) {
        return Some(s.to_owned());
    }
    if let Some(arr) = obj.get("enum").and_then(Value::as_array)
        && arr.len() == 1
        && let Some(s) = arr[0].as_str()
    {
        return Some(s.to_owned());
    }
    None
}

/// Adds `option` as another accepted shape of a property merged from union branches: equal
/// shapes collapse, different ones become (or extend) a bare `anyOf`.
fn merge_property_option(existing: &mut Value, option: &Value) {
    let option_key = canonical_json_string(option);
    let bare_any_of = existing
        .as_object()
        .filter(|obj| obj.len() == 1)
        .and_then(|obj| obj.get("anyOf"))
        .and_then(Value::as_array)
        .cloned();
    let mut options = bare_any_of.unwrap_or_else(|| vec![existing.clone()]);
    if options
        .iter()
        .any(|seen| canonical_json_string(seen) == option_key)
    {
        return;
    }
    options.push(option.clone());
    *existing = json!({ "anyOf": options });
}

/// An object shape merged from a union or intersection, ready to replace the parent's
/// `properties`, `required` and closure.
pub(super) struct MergedObject {
    properties: BTreeMap<String, Value>,
    required: BTreeSet<String>,
    closed: bool,
}

/// Writes a merged shape onto its parent, keeping every other parent keyword.
fn apply_merged_object(obj: &mut Map<String, Value>, merged: MergedObject) {
    obj.insert("type".to_owned(), json!("object"));
    obj.insert(
        "properties".to_owned(),
        Value::Object(merged.properties.into_iter().collect()),
    );
    if merged.required.is_empty() {
        obj.remove("required");
    } else {
        obj.insert(
            "required".to_owned(),
            Value::Array(merged.required.into_iter().map(Value::String).collect()),
        );
    }
    if merged.closed {
        obj.insert("additionalProperties".to_owned(), Value::Bool(false));
    }
}

/// Flattens a tagged union of plain objects into one object on `parent`: each property once,
/// the tag listing every value. Every branch must require the tag and all branches must be closed
/// or all open; a branch property that conflicts with the parent's own definition aborts.
fn try_flatten_tagged_anyof(
    branches: &[Value],
    parent: &Map<String, Value>,
) -> Option<MergedObject> {
    if branches.len() < 2 {
        return None;
    }
    let objs: Vec<&Map<String, Value>> = branches
        .iter()
        .map(plain_object_branch)
        .collect::<Option<_>>()?;
    let closed = objs.iter().filter(|obj| is_closed(obj)).count();
    if closed != 0 && closed != objs.len() {
        return None;
    }
    let branch_props: Vec<&Map<String, Value>> = objs
        .iter()
        .map(|obj| properties_of(obj))
        .collect::<Option<_>>()?;
    let branch_required: Vec<BTreeSet<String>> = objs.iter().map(|obj| required_of(obj)).collect();

    let mut candidate_keys: Vec<&String> = branch_props[0].keys().collect();
    candidate_keys.sort();
    let (tag_key, tag_values) = candidate_keys.into_iter().find_map(|key| {
        let mut tags = Vec::with_capacity(objs.len());
        let mut seen = BTreeSet::new();
        for (props, required) in branch_props.iter().zip(&branch_required) {
            if !required.contains(key.as_str()) {
                return None;
            }
            let tag = extract_single_string_tag(props.get(key.as_str())?)?;
            if !seen.insert(tag.clone()) {
                return None;
            }
            tags.push(tag);
        }
        tags.sort();
        Some((key.clone(), tags))
    })?;

    let parent_props = properties_of(parent);
    if parent_props.is_some_and(|props| props.contains_key(&tag_key)) {
        return None;
    }
    let mut properties: BTreeMap<String, Value> = parent_props
        .map(|props| props.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default();
    for props in &branch_props {
        for (name, prop) in *props {
            if name == &tag_key {
                continue;
            }
            if let Some(own) = parent_props.and_then(|p| p.get(name)) {
                if canonical_json_string(own) != canonical_json_string(prop) {
                    return None;
                }
                continue;
            }
            match properties.get_mut(name) {
                Some(existing) => merge_property_option(existing, prop),
                None => {
                    properties.insert(name.clone(), prop.clone());
                }
            }
        }
    }
    properties.insert(
        tag_key.clone(),
        json!({ "type": "string", "enum": tag_values }),
    );

    let mut shared = branch_required[0].clone();
    for required in &branch_required[1..] {
        shared = shared.intersection(required).cloned().collect();
    }
    let mut required = required_of(parent);
    required.extend(shared);
    required.insert(tag_key);
    Some(MergedObject {
        properties,
        required,
        closed: closed == objs.len() || is_closed(parent),
    })
}

/// Merges an `allOf` of plain objects into `parent`: properties must not conflict, `required`
/// is the union, and the branches must be all closed or all open.
fn try_flatten_simple_allof(
    branches: &[Value],
    parent: &Map<String, Value>,
) -> Option<MergedObject> {
    if branches.is_empty() {
        return None;
    }
    let objs: Vec<&Map<String, Value>> = branches
        .iter()
        .map(plain_object_branch)
        .collect::<Option<_>>()?;
    let closed = objs.iter().filter(|obj| is_closed(obj)).count();
    if closed != 0 && closed != objs.len() {
        return None;
    }
    let mut properties: BTreeMap<String, Value> = properties_of(parent)
        .map(|props| props.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default();
    let mut required = required_of(parent);
    for obj in &objs {
        for (name, prop) in properties_of(obj).into_iter().flatten() {
            match properties.get(name) {
                Some(existing)
                    if canonical_json_string(existing) != canonical_json_string(prop) =>
                {
                    return None;
                }
                Some(_) => {}
                None => {
                    properties.insert(name.clone(), prop.clone());
                }
            }
        }
        required.extend(required_of(obj));
    }
    Some(MergedObject {
        properties,
        required,
        closed: (closed > 0 && closed == objs.len()) || is_closed(parent),
    })
}

/// Folds the branches of a root union the diet could not flatten into the object wrapper as
/// optional properties, so the model still sees every argument a branch accepts. The parent's own
/// property definitions stay as they are; only keys every branch requires stay required.
fn fold_union_into_wrapper(obj: &mut Map<String, Value>, branches: &[Value]) {
    let mut properties: Map<String, Value> = properties_of(obj).cloned().unwrap_or_default();
    let parent_keys: BTreeSet<String> = properties.keys().cloned().collect();
    let mut shared: Option<BTreeSet<String>> = None;
    for branch in branches {
        let branch_obj = branch.as_object();
        for (name, prop) in branch_obj.and_then(properties_of).into_iter().flatten() {
            if parent_keys.contains(name) {
                continue;
            }
            match properties.get_mut(name) {
                Some(existing) => merge_property_option(existing, prop),
                None => {
                    properties.insert(name.clone(), prop.clone());
                }
            }
        }
        let branch_required = branch_obj.map(required_of).unwrap_or_default();
        shared = Some(match shared {
            None => branch_required,
            Some(prev) => prev.intersection(&branch_required).cloned().collect(),
        });
    }
    let mut required = required_of(obj);
    required.extend(shared.unwrap_or_default());
    apply_merged_object(
        obj,
        MergedObject {
            properties: properties.into_iter().collect(),
            required,
            closed: false,
        },
    );
}

/// Folds a root `allOf` the diet could not merge into the wrapper: every branch applies, so
/// its properties are added (the parent's own definitions win) and its required keys kept.
fn fold_all_of_into_wrapper(obj: &mut Map<String, Value>, branches: &[Value]) {
    let mut properties: Map<String, Value> = properties_of(obj).cloned().unwrap_or_default();
    let mut required = required_of(obj);
    for branch_obj in branches.iter().filter_map(Value::as_object) {
        for (name, prop) in properties_of(branch_obj).into_iter().flatten() {
            properties
                .entry(name.clone())
                .or_insert_with(|| prop.clone());
        }
        required.extend(required_of(branch_obj));
    }
    apply_merged_object(
        obj,
        MergedObject {
            properties: properties.into_iter().collect(),
            required,
            closed: false,
        },
    );
}

/// Root rule for an MCP `inputSchema`: it is an object. A combinator root with no object wrapper
/// is rejected; combinators left on an object wrapper after the diet are folded into it, and an
/// untyped root such as `{}` becomes an empty object schema.
pub(super) fn finalize_root(obj: &mut Map<String, Value>) -> Result<(), SchemaSanitizeError> {
    if obj.get("type") == Some(&json!(["object"])) {
        obj.insert("type".to_owned(), json!("object"));
    }
    let declared = obj.get("type");
    let is_wrapper = match declared {
        Some(kind) => kind.as_str() == Some("object"),
        None => obj.contains_key("properties"),
    };
    if !is_wrapper {
        if let Some(keyword) = ROOT_COMBINATORS.iter().find(|kw| obj.contains_key(**kw)) {
            return Err(SchemaSanitizeError::TopLevelCombinatorRejected { keyword });
        }
        if declared.is_some() {
            return Err(SchemaSanitizeError::InvalidSchemaRoot);
        }
    }
    obj.insert("type".to_owned(), json!("object"));
    for union_kw in ["anyOf", "oneOf"] {
        if let Some(Value::Array(branches)) = obj.remove(union_kw) {
            fold_union_into_wrapper(obj, &branches);
        }
    }
    if let Some(Value::Array(branches)) = obj.remove("allOf") {
        fold_all_of_into_wrapper(obj, &branches);
    }
    obj.remove("not");
    obj.remove("anyOf");
    obj.remove("oneOf");
    obj.remove("allOf");
    Ok(())
}

/// Rewrites `\uXXXX` escapes for non-ASCII characters in a `pattern` as the raw character: RE2,
/// which some model providers check tool schemas with, has no `\u` escape. Escaped backslashes and
/// ASCII escapes stay as written.
pub(super) fn portable_pattern(pattern: &str) -> Option<String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::with_capacity(pattern.len());
    let mut changed = false;
    let mut idx = 0;
    while idx < chars.len() {
        if chars[idx] != '\\' {
            out.push(chars[idx]);
            idx += 1;
            continue;
        }
        let run_start = idx;
        while idx < chars.len() && chars[idx] == '\\' {
            idx += 1;
        }
        let run = idx - run_start;
        let escapes_u = run % 2 == 1 && chars.get(idx) == Some(&'u');
        let hex: Option<String> = escapes_u
            .then(|| chars.get(idx + 1..idx + 5))
            .flatten()
            .filter(|digits| digits.iter().all(char::is_ascii_hexdigit))
            .map(|digits| digits.iter().collect());
        let decoded = hex
            .and_then(|digits| u32::from_str_radix(&digits, 16).ok())
            .filter(|code| *code >= 0x80)
            .and_then(char::from_u32);
        match decoded {
            Some(ch) => {
                out.extend(std::iter::repeat_n('\\', run - 1));
                out.push(ch);
                idx += 5;
                changed = true;
            }
            None => out.extend(std::iter::repeat_n('\\', run)),
        }
    }
    changed.then_some(out)
}

pub(super) fn diet_schema_node(
    node: &mut Value,
    is_optional_property: bool,
    opts: SchemaSanitizeOptions,
    depth: usize,
) -> Result<(), SchemaSanitizeError> {
    if depth > opts.max_depth {
        return Err(SchemaSanitizeError::DepthLimitExceeded {
            max_depth: opts.max_depth,
        });
    }
    let Some(obj) = node.as_object_mut() else {
        return Ok(());
    };

    // Strip redundant `additionalProperties: true`.
    if obj.get("additionalProperties") == Some(&Value::Bool(true)) {
        obj.remove("additionalProperties");
    }

    // Strip JS MAX_SAFE_INTEGER / MIN_SAFE_INTEGER bounds noise.
    for bound in ["minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum"] {
        if obj.get(bound).is_some_and(is_js_safe_int_bound) {
            obj.remove(bound);
        }
    }

    // Strip `application/json` string fallbacks inside `anyOf`/`oneOf` BEFORE recursing into
    // child branches (which strips standalone `contentMediaType: "application/json"` noise).
    for union_kw in ["anyOf", "oneOf"] {
        if let Some(Value::Array(branches)) = obj.get(union_kw).cloned() {
            let has_structured = branches.iter().any(is_structured_branch);
            if has_structured {
                let mut filtered: Vec<Value> = branches
                    .into_iter()
                    .filter(|b| !is_application_json_string_fallback(b))
                    .collect();
                if filtered.len() == 1 {
                    obj.remove(union_kw);
                    if let Some(only) = filtered.pop() {
                        unwrap_single_branch(obj, only);
                        return diet_schema_node(node, is_optional_property, opts, depth + 1);
                    }
                } else if !filtered.is_empty() {
                    obj.insert(union_kw.to_owned(), Value::Array(filtered));
                }
            }
        }
    }

    // Strip standalone `application/json` mediaType noise on string schemas.
    if obj.get("type").and_then(Value::as_str) == Some("string") {
        for key in ["contentMediaType", "mediaType"] {
            if obj
                .get(key)
                .and_then(Value::as_str)
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json"))
            {
                obj.remove(key);
            }
        }
    }

    // Normalize `required` set so we know which properties are optional before recursing into `properties`.
    let required_set: BTreeSet<String> = obj
        .get("required")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if obj.contains_key("required") {
        let sorted_req: Vec<Value> = required_set.iter().cloned().map(Value::String).collect();
        obj.insert("required".to_owned(), Value::Array(sorted_req));
    }

    // Recurse into child schemas in keyword-aware positions first (bottom-up flattening).
    if let Some(Value::Object(props)) = obj.get_mut("properties") {
        for (prop_name, child) in props.iter_mut() {
            let child_optional = !required_set.contains(prop_name);
            diet_schema_node(child, child_optional, opts, depth + 1)?;
        }
    }
    for map_kw in ["patternProperties", "dependentSchemas"] {
        if let Some(Value::Object(map)) = obj.get_mut(map_kw) {
            for child in map.values_mut() {
                diet_schema_node(child, false, opts, depth + 1)?;
            }
        }
    }
    if let Some(Value::Object(deps)) = obj.get_mut("dependencies") {
        for child in deps.values_mut() {
            if child.is_object() {
                diet_schema_node(child, false, opts, depth + 1)?;
            }
        }
    }
    for single_kw in SINGLE_SCHEMA_KEYWORDS {
        match obj.get_mut(*single_kw) {
            Some(child @ Value::Object(_)) => diet_schema_node(child, false, opts, depth + 1)?,
            Some(Value::Array(items)) => {
                for item in items.iter_mut() {
                    diet_schema_node(item, false, opts, depth + 1)?;
                }
            }
            _ => {}
        }
    }
    for arr_kw in SCHEMA_ARRAY_KEYWORDS {
        if let Some(Value::Array(items)) = obj.get_mut(*arr_kw) {
            for item in items.iter_mut() {
                diet_schema_node(item, false, opts, depth + 1)?;
            }
        }
    }

    // Optional `type: ["T", "null"]` simplification.
    if is_optional_property && let Some(Value::Array(types)) = obj.get("type").cloned() {
        let non_null: Vec<Value> = types
            .into_iter()
            .filter(|t| t.as_str() != Some("null"))
            .collect();
        if non_null.len() == 1 {
            if let Some(only) = non_null.into_iter().next() {
                obj.insert("type".to_owned(), only);
            }
        } else if !non_null.is_empty() {
            obj.insert("type".to_owned(), Value::Array(non_null));
        }
    }

    // Strip `application/json` string fallbacks and unrequested optional `null` branches in `anyOf`/`oneOf`.
    for union_kw in ["anyOf", "oneOf"] {
        if let Some(Value::Array(branches)) = obj.get(union_kw).cloned() {
            let has_structured = branches.iter().any(is_structured_branch);
            let mut filtered: Vec<Value> = branches
                .into_iter()
                .filter(|b| {
                    if has_structured && is_application_json_string_fallback(b) {
                        return false;
                    }
                    if is_optional_property && is_pure_null_schema(b) {
                        return false;
                    }
                    true
                })
                .collect();
            if filtered.len() == 1 {
                obj.remove(union_kw);
                if let Some(only) = filtered.pop() {
                    unwrap_single_branch(obj, only);
                    diet_schema_node(node, is_optional_property, opts, depth + 1)?;
                    return Ok(());
                }
            } else if !filtered.is_empty() {
                obj.insert(union_kw.to_owned(), Value::Array(filtered));
            }
        }
    }

    // Flatten tagged `anyOf` object branches and plain `allOf` objects into this node, keeping
    // the node's own keywords. Only an object (or untyped) node can take the merged shape.
    if is_object_node(obj)
        && let Some(Value::Array(branches)) = obj.get("anyOf")
        && let Some(merged) = try_flatten_tagged_anyof(branches, obj)
    {
        obj.remove("anyOf");
        apply_merged_object(obj, merged);
    }
    if is_object_node(obj)
        && let Some(Value::Array(branches)) = obj.get("allOf")
        && let Some(merged) = try_flatten_simple_allof(branches, obj)
    {
        obj.remove("allOf");
        apply_merged_object(obj, merged);
    }

    // RE2 has no `\u` escape: write non-ASCII pattern characters raw.
    if let Some(Value::String(pattern)) = obj.get("pattern")
        && let Some(portable) = portable_pattern(pattern)
    {
        obj.insert("pattern".to_owned(), Value::String(portable));
    }

    // Strip non-string enum noise.
    if let Some(Value::Array(values)) = obj.get("enum").cloned() {
        let declared_type = obj.get("type").and_then(Value::as_str);
        if declared_type == Some("boolean") && is_redundant_boolean_enum(&values) {
            obj.remove("enum");
        } else if declared_type == Some("string") {
            let strings: Vec<Value> = values.into_iter().filter(Value::is_string).collect();
            if strings.is_empty() {
                obj.remove("enum");
            } else {
                obj.insert("enum".to_owned(), Value::Array(strings));
            }
        } else if opts.strip_non_string_enums {
            let strings: Vec<Value> = values.iter().filter(|v| v.is_string()).cloned().collect();
            if strings.is_empty() {
                if declared_type.is_none()
                    && let Some(inferred) = infer_primitive_type_from_enum(&values)
                {
                    obj.insert("type".to_owned(), json!(inferred));
                }
                obj.remove("enum");
            } else {
                obj.insert("enum".to_owned(), Value::Array(strings));
            }
        }
    }

    Ok(())
}

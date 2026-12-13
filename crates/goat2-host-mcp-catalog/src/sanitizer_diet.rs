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
    for key in ["contentMediaType", "mediaType", "format"] {
        if obj
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json"))
        {
            return true;
        }
    }
    obj.get("description")
        .and_then(Value::as_str)
        .is_some_and(|d| d.to_ascii_lowercase().contains("application/json"))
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

fn unwrap_single_branch(parent: &mut Map<String, Value>, branch: Value) {
    let saved_desc = parent.remove("description");
    let saved_title = parent.remove("title");
    if let Value::Object(mut b_obj) = branch {
        if !b_obj.contains_key("description")
            && let Some(desc) = saved_desc
        {
            b_obj.insert("description".to_owned(), desc);
        }
        if !b_obj.contains_key("title")
            && let Some(title) = saved_title
        {
            b_obj.insert("title".to_owned(), title);
        }
        for (k, v) in b_obj {
            parent.insert(k, v);
        }
    }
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

fn try_flatten_tagged_anyof(branches: &[Value]) -> Option<Map<String, Value>> {
    if branches.len() < 2 {
        return None;
    }
    let mut branch_objs = Vec::with_capacity(branches.len());
    for b in branches {
        let obj = b.as_object()?;
        let is_obj = obj.get("type").and_then(Value::as_str) == Some("object")
            || obj.contains_key("properties");
        if !is_obj
            || obj.contains_key("anyOf")
            || obj.contains_key("oneOf")
            || obj.contains_key("allOf")
        {
            return None;
        }
        let props = obj.get("properties").and_then(Value::as_object)?;
        if props.is_empty() {
            return None;
        }
        branch_objs.push((obj, props));
    }

    // Find a shared discriminator property present in every branch with distinct single string values.
    let first_props = branch_objs[0].1;
    let mut candidate_keys: Vec<&String> = first_props.keys().collect();
    candidate_keys.sort();
    let mut chosen_tag: Option<(String, Vec<String>)> = None;
    for key in candidate_keys {
        let mut tags = Vec::with_capacity(branch_objs.len());
        let mut seen = BTreeSet::new();
        let mut ok = true;
        for (_, props) in &branch_objs {
            let Some(prop) = props.get(key.as_str()) else {
                ok = false;
                break;
            };
            let Some(tag_val) = extract_single_string_tag(prop) else {
                ok = false;
                break;
            };
            if !seen.insert(tag_val.clone()) {
                ok = false;
                break;
            }
            tags.push(tag_val);
        }
        if ok {
            tags.sort();
            chosen_tag = Some((key.clone(), tags));
            break;
        }
    }
    let (tag_key, tag_values) = chosen_tag?;

    let mut merged_props: BTreeMap<String, Value> = BTreeMap::new();
    for (_, props) in &branch_objs {
        for (k, v) in *props {
            if k == &tag_key {
                continue;
            }
            if let Some(existing) = merged_props.get(k) {
                if canonical_json_string(existing) != canonical_json_string(v) {
                    return None;
                }
            } else {
                merged_props.insert(k.clone(), v.clone());
            }
        }
    }
    merged_props.insert(
        tag_key,
        json!({
            "type": "string",
            "enum": tag_values,
        }),
    );

    // Intersection of required keys across all branches.
    let mut req_intersection: Option<BTreeSet<String>> = None;
    for (obj, _) in &branch_objs {
        let branch_req: BTreeSet<String> = obj
            .get("required")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        req_intersection = Some(match req_intersection {
            None => branch_req,
            Some(prev) => prev.intersection(&branch_req).cloned().collect(),
        });
    }
    let required: Vec<Value> = req_intersection
        .unwrap_or_default()
        .into_iter()
        .map(Value::String)
        .collect();

    let all_closed = branch_objs
        .iter()
        .all(|(obj, _)| obj.get("additionalProperties") == Some(&Value::Bool(false)));

    let mut out = Map::new();
    out.insert("type".to_owned(), json!("object"));
    out.insert(
        "properties".to_owned(),
        Value::Object(merged_props.into_iter().collect()),
    );
    if !required.is_empty() {
        out.insert("required".to_owned(), Value::Array(required));
    }
    if all_closed {
        out.insert("additionalProperties".to_owned(), Value::Bool(false));
    }
    Some(out)
}

fn try_flatten_simple_allof(
    branches: &[Value],
    existing_props: Option<&Map<String, Value>>,
    existing_req: Option<&[Value]>,
) -> Option<Map<String, Value>> {
    if branches.is_empty() {
        return None;
    }
    let mut merged_props: BTreeMap<String, Value> = BTreeMap::new();
    let mut required_union: BTreeSet<String> = BTreeSet::new();
    let mut any_closed = false;

    if let Some(props) = existing_props {
        for (k, v) in props {
            merged_props.insert(k.clone(), v.clone());
        }
    }
    if let Some(req) = existing_req {
        for r in req.iter().filter_map(Value::as_str) {
            required_union.insert(r.to_owned());
        }
    }

    for b in branches {
        let obj = b.as_object()?;
        if obj.contains_key("anyOf")
            || obj.contains_key("oneOf")
            || obj.contains_key("allOf")
            || obj.contains_key("not")
        {
            return None;
        }
        let is_obj = obj.get("type").and_then(Value::as_str) == Some("object")
            || obj.contains_key("properties")
            || obj.contains_key("required");
        if !is_obj {
            return None;
        }
        if let Some(props) = obj.get("properties").and_then(Value::as_object) {
            for (k, v) in props {
                if let Some(existing) = merged_props.get(k) {
                    if canonical_json_string(existing) != canonical_json_string(v) {
                        return None;
                    }
                } else {
                    merged_props.insert(k.clone(), v.clone());
                }
            }
        }
        if let Some(req) = obj.get("required").and_then(Value::as_array) {
            for r in req.iter().filter_map(Value::as_str) {
                required_union.insert(r.to_owned());
            }
        }
        if obj.get("additionalProperties") == Some(&Value::Bool(false)) {
            any_closed = true;
        }
    }

    let mut out = Map::new();
    out.insert("type".to_owned(), json!("object"));
    out.insert(
        "properties".to_owned(),
        Value::Object(merged_props.into_iter().collect()),
    );
    if !required_union.is_empty() {
        out.insert(
            "required".to_owned(),
            Value::Array(required_union.into_iter().map(Value::String).collect()),
        );
    }
    if any_closed {
        out.insert("additionalProperties".to_owned(), Value::Bool(false));
    }
    Some(out)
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
        if let Some(child) = obj.get_mut(*single_kw)
            && child.is_object()
        {
            diet_schema_node(child, false, opts, depth + 1)?;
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

    // Flatten simple tagged `anyOf` object branches.
    if let Some(Value::Array(branches)) = obj.get("anyOf")
        && let Some(flattened) = try_flatten_tagged_anyof(branches)
    {
        obj.remove("anyOf");
        let saved_desc = obj.remove("description");
        let saved_title = obj.remove("title");
        obj.clear();
        for (k, v) in flattened {
            obj.insert(k, v);
        }
        if let Some(desc) = saved_desc {
            obj.insert("description".to_owned(), desc);
        }
        if let Some(title) = saved_title {
            obj.insert("title".to_owned(), title);
        }
    }

    // Flatten simple mergeable `allOf` object branches (aborting if root properties conflict).
    if let Some(Value::Array(branches)) = obj.get("allOf")
        && let Some(merged) = try_flatten_simple_allof(
            branches,
            obj.get("properties").and_then(Value::as_object),
            obj.get("required")
                .and_then(Value::as_array)
                .map(Vec::as_slice),
        )
    {
        let root_closed = obj.get("additionalProperties") == Some(&Value::Bool(false));
        let saved_desc = obj.remove("description");
        let saved_title = obj.remove("title");
        obj.clear();
        for (k, v) in merged {
            obj.insert(k, v);
        }
        if root_closed {
            obj.insert("additionalProperties".to_owned(), Value::Bool(false));
        }
        if let Some(desc) = saved_desc {
            obj.insert("description".to_owned(), desc);
        }
        if let Some(title) = saved_title {
            obj.insert("title".to_owned(), title);
        }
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

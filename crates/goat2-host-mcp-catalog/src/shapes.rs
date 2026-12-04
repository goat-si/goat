//! Argument shapes for `goat_describe` and `goat_call` errors (docs/lanes/MCP-T3.md S3): the one-line
//! signature names only top-level keys, so path detail adds each structured argument's shape, and a
//! decode error names the first argument that does not fit and the shape it needs (GOAT 1 renders
//! nested fields on path detail, `packages/contracts/src/agentSurface/signature.ts:105-141`).

use serde_json::{Map, Value, json};

/// How deep [shape] spells nested objects before it writes `{..}`.
const DEPTH: usize = 2;
/// Enum values shown before `|..`.
const ENUM_SHOWN: usize = 8;

/// A compact shape of a JSON Schema: `{a, b?, c: [{id, value}]}`, `[string]`, `"x"|"y"`, `string|boolean`.
pub fn shape(schema: &Value) -> String {
    shape_at(schema, 0)
}

fn shape_at(schema: &Value, depth: usize) -> String {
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
                let parts: Vec<String> = branches.iter().map(|b| shape_at(b, depth)).collect();
                return parts.join(" | ");
            }
        }
    }
    match &schema["type"] {
        Value::String(t) if t == "array" => format!("[{}]", shape_at(&schema["items"], depth)),
        Value::String(t) if t == "object" || schema.get("properties").is_some() => {
            object_shape(schema, depth)
        }
        Value::String(t) => t.clone(),
        Value::Array(types) => {
            let names: Vec<&str> = types.iter().filter_map(Value::as_str).collect();
            names.join("|")
        }
        _ if schema.get("properties").is_some() => object_shape(schema, depth),
        _ => "any".into(),
    }
}

fn object_shape(schema: &Value, depth: usize) -> String {
    let Some(props) = schema["properties"].as_object() else {
        return match &schema["additionalProperties"] {
            Value::Object(_) => format!(
                "{{id: {}}}",
                shape_at(&schema["additionalProperties"], depth + 1)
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
                format!("{key}{optional}: {}", shape_at(prop, depth + 1))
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

/// An argument worth spelling out: an object, array, enum or union.
fn structured(schema: &Value) -> bool {
    matches!(schema["type"].as_str(), Some("object" | "array"))
        || ["properties", "enum", "oneOf", "anyOf"]
            .iter()
            .any(|k| schema.get(*k).is_some())
}

/// `{argument: shape}` for an entry's structured arguments, for path detail; None when it has none.
pub fn argument_shapes(entry: &Value) -> Option<Value> {
    let props = entry["inputSchema"]["properties"].as_object()?;
    let shapes: Map<String, Value> = props
        .iter()
        .filter(|(_, prop)| structured(prop))
        .map(|(key, prop)| (key.clone(), json!(shape(prop))))
        .collect();
    (!shapes.is_empty()).then_some(Value::Object(shapes))
}

/// The first argument in `args` that does not fit `schema` (a dotted path, `[i]` for array items)
/// and what it needs: missing, unknown (the key is not echoed), or the shape of the expected value.
pub fn misfit(schema: &Value, args: &Value) -> Option<(String, String)> {
    misfit_at(schema, args, "")
}

fn misfit_at(schema: &Value, value: &Value, path: &str) -> Option<(String, String)> {
    let join = |key: &str| {
        if path.is_empty() {
            key.to_owned()
        } else {
            format!("{path}.{key}")
        }
    };
    // anyOf: at least one branch fits; oneOf: exactly one does.
    for (key, exactly_one) in [("anyOf", false), ("oneOf", true)] {
        if let Some(branches) = schema[key].as_array() {
            let fitting = branches
                .iter()
                .filter(|b| misfit_at(b, value, path).is_none())
                .count();
            if fitting == 0 || (exactly_one && fitting > 1) {
                return Some((path.to_owned(), shape(schema)));
            }
        }
    }
    let in_enum = schema["enum"]
        .as_array()
        .is_none_or(|values| values.contains(value));
    if !in_enum || schema.get("const").is_some_and(|c| c != value) {
        return Some((path.to_owned(), shape(schema)));
    }
    if !fits_type(schema, value) {
        return Some((path.to_owned(), shape(schema)));
    }
    if let Some(obj) = value.as_object() {
        for key in required(schema) {
            if !obj.contains_key(key) {
                return Some((
                    join(key),
                    format!("missing; {}", shape(&schema["properties"][key])),
                ));
            }
        }
    }
    if let (Some(obj), Some(props)) = (value.as_object(), schema["properties"].as_object()) {
        for (key, item) in obj {
            match props.get(key) {
                Some(prop) => {
                    if let Some(found) = misfit_at(prop, item, &join(key)) {
                        return Some(found);
                    }
                }
                None if schema["additionalProperties"] == json!(false) => {
                    let known: Vec<&str> = props.keys().map(String::as_str).collect();
                    // The unknown key itself is never echoed: a caller's key may hold anything.
                    let at = if path.is_empty() { "args" } else { path };
                    let want = format!("an unknown argument; expected only {}", known.join(", "));
                    return Some((at.to_owned(), want));
                }
                None => {}
            }
        }
    }
    if let (Some(items), Some(item_schema)) = (value.as_array(), schema.get("items")) {
        for (i, item) in items.iter().enumerate() {
            if let Some(found) = misfit_at(item_schema, item, &format!("{path}[{i}]")) {
                return Some(found);
            }
        }
    }
    None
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
        let map_options = json!({"title": "t", "modelSelection": {"instanceId": "codex", "model": "m", "options": {"reasoningEffort": "xhigh"}}});
        let (arg, want) = misfit(schema, &map_options).unwrap();
        assert_eq!(arg, "modelSelection.options");
        assert_eq!(want, "[{id, value}]");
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
        // modelSelection needs instanceId or its alias providerInstanceId (an anyOf of required keys).
        let no_instance = json!({"title": "t", "modelSelection": {"model": "m"}});
        let (arg, want) = misfit(schema, &no_instance).unwrap();
        assert_eq!(arg, "modelSelection");
        assert!(want.contains("instanceId"), "{want}");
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
}

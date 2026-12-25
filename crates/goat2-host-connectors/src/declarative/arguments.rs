//! Checks the arguments of a call against the tool's inputs.

use serde_json::Value;

use super::manifest::{InputFormat, InputSpec, InputType, ToolDefinition};
use super::template::Arguments;

/// Longest accepted string argument, in bytes.
pub const MAX_STRING_BYTES: usize = 256 * 1024;
/// Most entries of a list argument.
pub const MAX_LIST_ITEMS: usize = 100;

/// The arguments with defaults filled in. An argument the tool does not declare is refused, so a call can never carry
/// a value (a recipient, for example) that the request does not use.
pub fn resolve(tool: &ToolDefinition, given: &Value) -> Result<Arguments, String> {
    let empty = serde_json::Map::new();
    let given = match given {
        Value::Object(map) => map,
        Value::Null => &empty,
        _ => return Err("The arguments must be a JSON object.".to_owned()),
    };
    if let Some(unknown) = given.keys().find(|name| !tool.input.contains_key(*name)) {
        return Err(format!(
            "'{unknown}' is not an argument of '{}'.",
            tool.name
        ));
    }
    let mut out = Arguments::new();
    for (name, input) in &tool.input {
        match given.get(name).filter(|v| !v.is_null()) {
            Some(value) => {
                check_value(name, input, value)?;
                out.insert(name.clone(), value.clone());
            }
            None if input.required => return Err(format!("'{name}' is required.")),
            None => {
                if let Some(default) = &input.default {
                    out.insert(name.clone(), default.clone());
                }
            }
        }
    }
    Ok(out)
}

/// Whether `value` fits `input`.
pub fn check_value(name: &str, input: &InputSpec, value: &Value) -> Result<(), String> {
    let fits = match input.kind {
        InputType::String => value.as_str().is_some_and(|s| s.len() <= MAX_STRING_BYTES),
        InputType::Integer => value.is_i64() || value.is_u64(),
        InputType::Number => value.is_number(),
        InputType::Boolean => value.is_boolean(),
        InputType::Object => value.is_object(),
        InputType::StringList => value.as_array().is_some_and(|items| {
            items.len() <= MAX_LIST_ITEMS
                && items
                    .iter()
                    .all(|i| i.as_str().is_some_and(|s| s.len() <= MAX_STRING_BYTES))
        }),
    };
    if !fits {
        return Err(format!("'{name}' has the wrong type or is too long."));
    }
    let Some(text) = value.as_str() else {
        return Ok(());
    };
    if !input.choices.is_empty() && !input.choices.iter().any(|c| c == text) {
        return Err(format!(
            "'{name}' must be one of: {}.",
            input.choices.join(", ")
        ));
    }
    match input.format {
        Some(InputFormat::Email) if !is_email(text) => {
            Err(format!("'{name}' must be an email address."))
        }
        _ => Ok(()),
    }
}

/// One plain address: no display name, no list.
fn is_email(text: &str) -> bool {
    let Some((local, domain)) = text.split_once('@') else {
        return false;
    };
    let ok = |part: &str, extra: &[u8]| {
        !part.is_empty()
            && !part.starts_with('.')
            && !part.ends_with('.')
            && !part.contains("..")
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || extra.contains(&b))
    };
    text.len() <= 254 && domain.contains('.') && ok(domain, b"") && ok(local, b"_+'#&!")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool() -> ToolDefinition {
        serde_json::from_value(json!({
            "name": "create_note", "description": "d", "effect": "write",
            "input": {
                "title": { "type": "string", "required": true },
                "count": { "type": "integer", "default": 5 },
                "kind": { "type": "string", "enum": ["a", "b"] },
                "mail": { "type": "string", "format": "email" },
                "tags": { "type": "string_list" }
            },
            "request": { "method": "POST" }
        }))
        .unwrap()
    }

    #[test]
    fn fills_defaults_and_drops_nulls() {
        let args = resolve(&tool(), &json!({ "title": "t", "kind": null })).unwrap();
        assert_eq!(json!(args), json!({ "title": "t", "count": 5 }));
    }

    #[test]
    fn refuses_what_the_tool_does_not_declare() {
        for bad in [
            json!({}),
            json!([]),
            json!({ "title": 1 }),
            json!({ "title": "t", "to": "someone@example.com" }),
            json!({ "title": "t", "count": 1.5 }),
            json!({ "title": "t", "kind": "c" }),
            json!({ "title": "t", "tags": ["a", 1] }),
            json!({ "title": "t", "tags": vec!["a"; MAX_LIST_ITEMS + 1] }),
            json!({ "title": "x".repeat(MAX_STRING_BYTES + 1) }),
        ] {
            assert!(resolve(&tool(), &bad).is_err(), "{bad:.80}");
        }
    }

    #[test]
    fn an_email_is_one_plain_address() {
        for good in ["a@example.com", "first.last+tag@sub.example.co"] {
            assert!(is_email(good), "{good}");
        }
        for bad in [
            "",
            "a",
            "a@b",
            "a@b.c@d.e",
            "a b@c.de",
            "A <a@b.de>",
            "a@b.de,c@d.ef",
            "a/../b@c.de",
            ".a@b.de",
            "a@.de",
        ] {
            assert!(!is_email(bad), "{bad}");
        }
    }
}

//! `{{input}}` placeholders for the path, query and body of a request.
//!
//! A placeholder is replaced once by one argument. There are no conditions, loops, functions or nested
//! placeholders: the text an argument brings is never read as a template again.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

/// The resolved arguments of one call, by input name.
pub type Arguments = BTreeMap<String, Value>;

/// The name a `$each` value uses for the current entry.
pub const EACH_ITEM: &str = "item";
/// The key that maps one list input over a JSON value: `{"$each": "to", "value": {...}}`.
pub const EACH_KEY: &str = "$each";
const EACH_VALUE_KEY: &str = "value";
/// Deepest accepted nesting of a JSON body.
pub const MAX_BODY_DEPTH: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    #[error("a placeholder must be written {{{{name}}}} with a plain input name")]
    Syntax,
    #[error("'{0}' would leave the path")]
    UnsafePath(String),
    #[error("'{0}' has no value")]
    Missing(String),
    #[error("'$each' takes one list input and one value, and cannot be nested")]
    Each,
    #[error("the body is nested too deeply")]
    TooDeep,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment<'a> {
    Text(&'a str),
    Input(&'a str),
}

/// Whether `name` can name an input.
pub fn is_input_name(name: &str) -> bool {
    name.len() <= 64
        && name.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Splits a template into text and placeholders.
pub fn parse(template: &str) -> Result<Vec<Segment<'_>>, TemplateError> {
    let mut out = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let (text, after) = rest.split_at(start);
        push_text(&mut out, text)?;
        let (name, tail) = after[2..].split_once("}}").ok_or(TemplateError::Syntax)?;
        if !is_input_name(name) {
            return Err(TemplateError::Syntax);
        }
        out.push(Segment::Input(name));
        rest = tail;
    }
    push_text(&mut out, rest)?;
    Ok(out)
}

fn push_text<'a>(out: &mut Vec<Segment<'a>>, text: &'a str) -> Result<(), TemplateError> {
    if text.contains("}}") {
        return Err(TemplateError::Syntax);
    }
    if !text.is_empty() {
        out.push(Segment::Text(text));
    }
    Ok(())
}

/// The input a template consists of, when it is one placeholder and nothing else.
pub fn whole_input(template: &str) -> Option<&str> {
    match parse(template).ok()?.as_slice() {
        [Segment::Input(name)] => Some(name),
        _ => None,
    }
}

/// How the inputs of a JSON body are used, for validation.
#[derive(Debug, Default)]
pub struct BodyInputs {
    /// Inputs that stand alone, so their JSON value is put in as it is.
    pub whole: BTreeSet<String>,
    /// Inputs inside a longer text.
    pub embedded: BTreeSet<String>,
    /// List inputs of a `$each`.
    pub each: BTreeSet<String>,
}

/// Collects the inputs of a JSON body and checks its shape.
pub fn body_inputs(template: &Value) -> Result<BodyInputs, TemplateError> {
    let mut out = BodyInputs::default();
    collect(template, false, 0, &mut out)?;
    Ok(out)
}

fn collect(
    value: &Value,
    in_each: bool,
    depth: usize,
    out: &mut BodyInputs,
) -> Result<(), TemplateError> {
    if depth > MAX_BODY_DEPTH {
        return Err(TemplateError::TooDeep);
    }
    match value {
        Value::String(text) => {
            let segments = parse(text)?;
            let whole = segments.len() == 1;
            for segment in segments {
                let Segment::Input(name) = segment else {
                    continue;
                };
                if name == EACH_ITEM {
                    if !in_each {
                        return Err(TemplateError::Each);
                    }
                } else if whole {
                    out.whole.insert(name.to_owned());
                } else {
                    out.embedded.insert(name.to_owned());
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect(item, in_each, depth + 1, out)?;
            }
        }
        Value::Object(map) => {
            if let Some((list, each)) = each_of(map)? {
                if in_each {
                    return Err(TemplateError::Each);
                }
                out.each.insert(list.to_owned());
                return collect(each, true, depth + 1, out);
            }
            for (key, item) in map {
                if key.contains("{{") || key.contains("}}") {
                    return Err(TemplateError::Syntax);
                }
                collect(item, in_each, depth + 1, out)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn each_of(map: &Map<String, Value>) -> Result<Option<(&str, &Value)>, TemplateError> {
    let Some(list) = map.get(EACH_KEY) else {
        return Ok(None);
    };
    match (list.as_str(), map.get(EACH_VALUE_KEY), map.len()) {
        (Some(list), Some(value), 2) if is_input_name(list) && list != EACH_ITEM => {
            Ok(Some((list, value)))
        }
        _ => Err(TemplateError::Each),
    }
}

/// Fills a JSON body. An entry whose whole value is an absent input is left out.
pub fn render_json(template: &Value, args: &Arguments) -> Result<Value, TemplateError> {
    Ok(fill(template, args, None)?.unwrap_or(Value::Null))
}

fn fill(
    template: &Value,
    args: &Arguments,
    item: Option<&Value>,
) -> Result<Option<Value>, TemplateError> {
    Ok(match template {
        Value::String(text) => {
            if let Some(name) = whole_input(text) {
                return Ok(lookup(name, args, item).cloned());
            }
            let mut out = String::new();
            for segment in parse(text)? {
                match segment {
                    Segment::Text(text) => out.push_str(text),
                    Segment::Input(name) => {
                        let value = lookup(name, args, item);
                        out.push_str(&scalar(name, value)?);
                    }
                }
            }
            Some(Value::String(out))
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for entry in items {
                out.extend(fill(entry, args, item)?);
            }
            Some(Value::Array(out))
        }
        Value::Object(map) => {
            if let Some((list, each)) = each_of(map)? {
                let Some(Value::Array(entries)) = args.get(list) else {
                    return Ok(None);
                };
                let mut out = Vec::with_capacity(entries.len());
                for entry in entries {
                    out.extend(fill(each, args, Some(entry))?);
                }
                return Ok(Some(Value::Array(out)));
            }
            let mut out = Map::new();
            for (key, entry) in map {
                if let Some(value) = fill(entry, args, item)? {
                    out.insert(key.clone(), value);
                }
            }
            Some(Value::Object(out))
        }
        other => Some(other.clone()),
    })
}

fn lookup<'a>(name: &str, args: &'a Arguments, item: Option<&'a Value>) -> Option<&'a Value> {
    if name == EACH_ITEM {
        item
    } else {
        args.get(name)
    }
}

fn scalar(name: &str, value: Option<&Value>) -> Result<String, TemplateError> {
    match value {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(v @ (Value::Number(_) | Value::Bool(_))) => Ok(v.to_string()),
        _ => Err(TemplateError::Missing(name.to_owned())),
    }
}

/// Fills an HTML body: every value is escaped, and its line breaks become `<br/>`.
pub fn render_html(template: &str, args: &Arguments) -> Result<String, TemplateError> {
    let mut out = String::new();
    for segment in parse(template)? {
        match segment {
            Segment::Text(text) => out.push_str(text),
            Segment::Input(name) => {
                for c in scalar(name, args.get(name))?.chars() {
                    match c {
                        '&' => out.push_str("&amp;"),
                        '<' => out.push_str("&lt;"),
                        '>' => out.push_str("&gt;"),
                        '"' => out.push_str("&quot;"),
                        '\'' => out.push_str("&#39;"),
                        '\n' => out.push_str("<br/>"),
                        '\r' => {}
                        c => out.push(c),
                    }
                }
            }
        }
    }
    Ok(out)
}

/// Fills a path. Each value is one encoded segment, or several when its name is in `multi_segment`.
/// No segment of the result may be empty, `.` or `..`, whichever parts it was put together from.
pub fn render_path(
    template: &str,
    args: &Arguments,
    multi_segment: &BTreeSet<String>,
) -> Result<String, TemplateError> {
    let mut out = String::new();
    for segment in parse(template)? {
        match segment {
            Segment::Text(text) => out.push_str(text),
            Segment::Input(name) => {
                let value = scalar(name, args.get(name))?;
                if value.is_empty() {
                    return Err(TemplateError::UnsafePath(name.to_owned()));
                }
                if multi_segment.contains(name) {
                    let parts: Vec<String> = value
                        .strip_prefix('/')
                        .unwrap_or(&value)
                        .split('/')
                        .map(percent_encode)
                        .collect();
                    out.push_str(&parts.join("/"));
                } else {
                    out.push_str(&percent_encode(&value));
                }
            }
        }
    }
    // A path written with a closing slash keeps it.
    let checked = match template.strip_suffix('/') {
        Some(_) => out.strip_suffix('/').unwrap_or(&out),
        None => out.as_str(),
    };
    let safe = checked.is_empty()
        || checked
            .strip_prefix('/')
            .is_some_and(|tail| tail.split('/').all(|part| !matches!(part, "" | "." | "..")));
    if safe {
        Ok(out)
    } else {
        Err(TemplateError::UnsafePath("the path".to_owned()))
    }
}

/// Fills one query value. `None` leaves the parameter out: it is one absent input.
pub fn render_query(template: &str, args: &Arguments) -> Result<Option<String>, TemplateError> {
    if let Some(name) = whole_input(template)
        && !args.contains_key(name)
    {
        return Ok(None);
    }
    let mut out = String::new();
    for segment in parse(template)? {
        match segment {
            Segment::Text(text) => out.push_str(text),
            Segment::Input(name) => out.push_str(&scalar(name, args.get(name))?),
        }
    }
    Ok(Some(out))
}

/// Encodes everything except the RFC 3986 unreserved characters.
pub fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(value: Value) -> Arguments {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn placeholders_are_plain_names_only() {
        assert_eq!(
            parse("/a/{{id}}/b").unwrap(),
            [
                Segment::Text("/a/"),
                Segment::Input("id"),
                Segment::Text("/b")
            ]
        );
        for bad in [
            "{{",
            "{{}}",
            "{{ id }}",
            "{{a.b}}",
            "{{a|b}}",
            "}}",
            "{{a}}}}",
            "{{{{a}}}}",
            "{{1a}}",
            "{{a",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_path_value_stays_one_segment() {
        let none = BTreeSet::new();
        let path = |v: &str| render_path("/items/{{id}}", &args(json!({ "id": v })), &none);
        assert_eq!(path("a/b?c#d").unwrap(), "/items/a%2Fb%3Fc%23d");
        assert_eq!(path("%2e%2e").unwrap(), "/items/%252e%252e");
        assert_eq!(path("한").unwrap(), "/items/%ED%95%9C");
        for bad in ["", ".", ".."] {
            assert!(path(bad).is_err(), "{bad:?}");
        }
        // Two harmless values may not add up to a parent segment.
        assert!(render_path("/a/{{x}}{{y}}", &args(json!({ "x": ".", "y": "." })), &none).is_err());
    }

    #[test]
    fn a_path_input_keeps_its_segments_and_cannot_climb() {
        let multi = BTreeSet::from(["path".to_owned()]);
        let path = |v: &str| render_path("/{{path}}", &args(json!({ "path": v })), &multi);
        assert_eq!(path("a/b c").unwrap(), "/a/b%20c");
        assert_eq!(path("/a/b").unwrap(), "/a/b");
        for bad in ["a/../b", "..", "a//b", "a/", "./a", "//evil.example.com"] {
            assert!(path(bad).is_err(), "{bad}");
        }
        assert_eq!(path("https:evil@x").unwrap(), "/https%3Aevil%40x");
    }

    #[test]
    fn json_bodies_keep_types_and_leave_out_absent_inputs() {
        let body = json!({
            "count": "{{n}}", "note": "n={{n}}", "gone": "{{absent}}",
            "to": { "$each": "to", "value": { "address": "{{item}}" } },
            "list": ["{{absent}}", "x"]
        });
        assert_eq!(
            render_json(&body, &args(json!({ "n": 3, "to": ["a", "b"] }))).unwrap(),
            json!({ "count": 3, "note": "n=3", "to": [{ "address": "a" }, { "address": "b" }], "list": ["x"] })
        );
        // A value that looks like a template is text.
        assert_eq!(
            render_json(
                &json!({ "a": "{{x}}", "b": "-{{x}}" }),
                &args(json!({ "x": "{{n}}", "n": 1 }))
            )
            .unwrap(),
            json!({ "a": "{{n}}", "b": "-{{n}}" })
        );
    }

    #[test]
    fn each_is_flat_and_complete() {
        for bad in [
            json!({ "$each": "to" }),
            json!({ "$each": "to", "value": 1, "more": 1 }),
            json!({ "$each": 1, "value": 1 }),
            json!({ "$each": "to", "value": { "$each": "cc", "value": "{{item}}" } }),
            json!("{{item}}"),
            json!({ "{{key}}": 1 }),
        ] {
            assert!(body_inputs(&bad).is_err(), "{bad}");
        }
        let mut deep = json!(1);
        for _ in 0..=MAX_BODY_DEPTH {
            deep = json!([deep]);
        }
        assert_eq!(body_inputs(&deep).unwrap_err(), TemplateError::TooDeep);
    }

    #[test]
    fn html_values_are_escaped() {
        assert_eq!(
            render_html("<p>{{t}}</p>", &args(json!({ "t": "<img src='x'>\n&" }))).unwrap(),
            "<p>&lt;img src=&#39;x&#39;&gt;<br/>&amp;</p>"
        );
    }
}

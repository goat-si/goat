//! Fail-closed YAML subset: plain block mappings and scalar sequences only. Quoting, flow
//! collections, tags, anchors, aliases, block scalars, multiline values, and ambiguous scalar
//! syntax are refused. JSON is parsed separately with duplicate-key checks.
use serde_json::{Map, Value};

struct Line<'a> {
    indent: usize,
    text: &'a str,
}
pub(super) fn parse(source: &[u8]) -> Option<Value> {
    let text = std::str::from_utf8(source).ok()?;
    let mut lines = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if line.contains('\t') || line.trim_end() != line {
            return None;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        if indent > 32 {
            return None;
        }
        lines.push(Line {
            indent,
            text: &line[indent..],
        });
        if lines.len() > 2048 {
            return None;
        }
    }
    if lines.first()?.indent != 0 {
        return None;
    }
    let mut cursor = 0;
    let value = block(&lines, &mut cursor, 0, 0)?;
    if cursor == lines.len() {
        Some(value)
    } else {
        None
    }
}
fn scalar(s: &str) -> Option<Value> {
    if s.is_empty() {
        return Some(Value::Null);
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b" _-./".contains(&b))
    {
        return None;
    }
    match s {
        "null" | "Null" | "NULL" | "~" => Some(Value::Null),
        "true" => Some(Value::Bool(true)),
        "false" => Some(Value::Bool(false)),
        _ => {
            if s.bytes().next()?.is_ascii_digit() {
                return None;
            }
            Some(Value::String(s.to_owned()))
        }
    }
}
fn block(lines: &[Line<'_>], cursor: &mut usize, indent: usize, depth: usize) -> Option<Value> {
    if depth > 16 {
        return None;
    }
    if lines.get(*cursor)?.indent != indent {
        return None;
    }
    if lines[*cursor].text.starts_with("- ") {
        let mut values = Vec::new();
        while let Some(line) = lines.get(*cursor) {
            if line.indent < indent {
                break;
            }
            if line.indent != indent {
                return None;
            }
            let text = line.text.strip_prefix("- ")?;
            let value = scalar(text)?;
            if value.is_null() {
                return None;
            }
            values.push(value);
            *cursor += 1;
        }
        return Some(Value::Array(values));
    }
    let mut values = Map::new();
    while let Some(line) = lines.get(*cursor) {
        if line.indent < indent {
            break;
        }
        if line.indent != indent {
            return None;
        }
        let (key, rest) = line.text.split_once(':')?;
        if key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            || (!rest.is_empty() && !rest.starts_with(' '))
        {
            return None;
        }
        *cursor += 1;
        let value =
            if rest.is_empty() && lines.get(*cursor).is_some_and(|next| next.indent > indent) {
                let child_indent = lines[*cursor].indent;
                block(lines, cursor, child_indent, depth + 1)?
            } else {
                scalar(rest.strip_prefix(' ').unwrap_or(rest))?
            };
        if values.insert(key.to_owned(), value).is_some() {
            return None;
        }
    }
    Some(Value::Object(values))
}

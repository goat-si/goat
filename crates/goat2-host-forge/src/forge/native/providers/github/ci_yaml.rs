//! A bounded, deliberately restricted parser for workflow_dispatch definitions.
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Clone, Debug)]
enum Node {
    Null,
    Scalar(Value),
    Map(Vec<(String, Node)>),
    Seq(Vec<Node>),
}
impl Node {
    fn get(&self, key: &str) -> Option<&Self> {
        if let Self::Map(pairs) = self {
            pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v)
        } else {
            None
        }
    }
    fn str(&self) -> Option<&str> {
        if let Self::Scalar(Value::String(s)) = self {
            Some(s)
        } else {
            None
        }
    }
}
struct Line<'a> {
    indent: usize,
    text: &'a str,
}
struct Parser<'a> {
    lines: Vec<Line<'a>>,
    at: usize,
    nodes: usize,
}
impl<'a> Parser<'a> {
    fn node(&mut self, depth: usize) -> Result<(), ()> {
        self.nodes += 1;
        if depth > 32 || self.nodes > 4096 {
            Err(())
        } else {
            Ok(())
        }
    }
    fn block(&mut self, indent: usize, depth: usize) -> Result<Node, ()> {
        self.node(depth)?;
        let sequence = self.lines.get(self.at).ok_or(())?.text.starts_with("- ");
        let mut entries = Vec::new();
        let mut seq = Vec::new();
        let mut seen = HashSet::new();
        while let Some(line) = self.lines.get(self.at) {
            if line.indent < indent {
                break;
            }
            if line.indent != indent {
                return Err(());
            }
            let text = line.text;
            if sequence {
                let value = text.strip_prefix("- ").ok_or(())?;
                self.at += 1;
                seq.push(self.value(value, indent, depth + 1)?);
            } else {
                let (key, value) = split_pair(text)?;
                let key = parse_key(key)?;
                if !seen.insert(key.clone()) {
                    return Err(());
                }
                self.node(depth + 1)?;
                self.node(depth + 2)?;
                self.at += 1;
                entries.push((key, self.value(value, indent, depth + 2)?));
            }
        }
        Ok(if sequence {
            Node::Seq(seq)
        } else {
            Node::Map(entries)
        })
    }
    fn value(&mut self, text: &str, indent: usize, depth: usize) -> Result<Node, ()> {
        let text = strip_comment(text).trim();
        if text.is_empty() {
            return if self.lines.get(self.at).is_some_and(|l| {
                l.indent > indent || (l.indent == indent && l.text.starts_with("- "))
            }) {
                let next = self.lines[self.at].indent;
                self.block(next, depth)
            } else {
                Ok(Node::Null)
            };
        }
        if text.starts_with('|') || text.starts_with('>') {
            if !matches!(text, "|" | "|-" | "|+" | ">" | ">-" | ">+") {
                return Err(());
            }
            let mut pieces = Vec::new();
            while self.lines.get(self.at).is_some_and(|l| l.indent > indent) {
                pieces.push(self.lines[self.at].text);
                self.at += 1;
            }
            let mut s = pieces.join(if text.starts_with('>') { " " } else { "\n" });
            if !text.ends_with('-') {
                s.push('\n');
            }
            return Ok(Node::Scalar(json!(s)));
        }
        self.node(depth)?;
        if text.starts_with('[') || text.starts_with('{') {
            let mut nodes = self.nodes;
            let node = flow(text, depth, &mut nodes)?;
            self.nodes = nodes;
            if self.nodes > 4096 {
                return Err(());
            }
            return Ok(node);
        }
        scalar(text)
    }
}
fn strip_comment(s: &str) -> &str {
    let mut quote = '\0';
    let mut escaped = false;
    let mut prev = ' ';
    for (i, c) in s.char_indices() {
        if quote == '"' && c == '\\' && !escaped {
            escaped = true;
            continue;
        }
        if !escaped && (c == '\'' || c == '"') {
            if quote == '\0' {
                quote = c;
            } else if quote == c {
                quote = '\0';
            }
        }
        if c == '#' && quote == '\0' && prev.is_whitespace() {
            return &s[..i];
        }
        escaped = false;
        prev = c;
    }
    s
}
fn split_pair(s: &str) -> Result<(&str, &str), ()> {
    let mut quote = '\0';
    let mut escaped = false;
    let mut depth = 0_usize;
    for (i, c) in s.char_indices() {
        if quote == '\0' && (c == '[' || c == '{') {
            depth += 1;
        }
        if quote == '\0' && (c == ']' || c == '}') {
            depth = depth.saturating_sub(1);
        }
        if quote == '"' && c == '\\' && !escaped {
            escaped = true;
            continue;
        }
        if !escaped && (c == '\'' || c == '"') {
            if quote == '\0' {
                quote = c;
            } else if quote == c {
                quote = '\0';
            }
        }
        if c == ':'
            && quote == '\0'
            && depth == 0
            && s[i + 1..].chars().next().is_none_or(char::is_whitespace)
        {
            return Ok((&s[..i], &s[i + 1..]));
        }
        escaped = false;
    }
    Err(())
}

/// The items of a flow collection's inside, split at top-level commas (quotes and nested
/// collections respected). A trailing comma leaves no empty last item, as in YAML.
fn flow_items(s: &str) -> Result<Vec<&str>, ()> {
    let mut out = Vec::new();
    let (mut start, mut depth, mut quote, mut escaped) = (0, 0_usize, '\0', false);
    for (i, c) in s.char_indices() {
        if quote == '"' && c == '\\' && !escaped {
            escaped = true;
            continue;
        }
        if !escaped && (c == '\'' || c == '"') {
            if quote == '\0' {
                quote = c;
            } else if quote == c {
                quote = '\0';
            }
        } else if quote == '\0' && (c == '[' || c == '{') {
            depth += 1;
        } else if quote == '\0' && (c == ']' || c == '}') {
            depth = depth.checked_sub(1).ok_or(())?;
        } else if quote == '\0' && depth == 0 && c == ',' {
            out.push(&s[start..i]);
            start = i + 1;
        }
        escaped = false;
    }
    if quote != '\0' || depth != 0 {
        return Err(());
    }
    if !s[start..].trim().is_empty() {
        out.push(&s[start..]);
    }
    if out.iter().any(|item| item.trim().is_empty()) {
        return Err(());
    }
    Ok(out)
}

/// A one-line flow collection (`[a, b]`, `{a: 1, "b": [x]}`), nested to the helper's depth and
/// node limits, with unique keys (the helper parses with `uniqueKeys: true`).
fn flow(text: &str, depth: usize, nodes: &mut usize) -> Result<Node, ()> {
    *nodes += 1;
    if depth > 32 || *nodes > 4096 {
        return Err(());
    }
    let text = text.trim();
    if let Some(inner) = text.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
        let mut items = Vec::new();
        for item in flow_items(inner)? {
            items.push(flow(item, depth + 1, nodes)?);
        }
        return Ok(Node::Seq(items));
    }
    if let Some(inner) = text.strip_prefix('{').and_then(|v| v.strip_suffix('}')) {
        let mut entries: Vec<(String, Node)> = Vec::new();
        for item in flow_items(inner)? {
            let item = item.trim();
            // A quoted key may be followed directly by its colon (JSON style).
            let (key, value) = match split_pair(item) {
                Ok(pair) => pair,
                Err(()) if item.starts_with('"') || item.starts_with('\'') => {
                    let close = item[1..]
                        .find(item.chars().next().unwrap_or('"'))
                        .ok_or(())?
                        + 1;
                    let rest = item[close + 1..].trim_start().strip_prefix(':').ok_or(())?;
                    (&item[..=close], rest)
                }
                Err(()) => (item, ""),
            };
            let key = parse_key(key)?;
            if entries.iter().any(|(existing, _)| *existing == key) {
                return Err(());
            }
            let value = value.trim();
            let node = if value.is_empty() {
                Node::Null
            } else {
                flow(value, depth + 1, nodes)?
            };
            entries.push((key, node));
        }
        return Ok(Node::Map(entries));
    }
    if text.starts_with(['[', '{', ']', '}']) {
        return Err(());
    }
    scalar(text)
}
fn parse_key(s: &str) -> Result<String, ()> {
    scalar(s.trim())?.str().map(str::to_owned).ok_or(())
}
fn double_quoted(s: &str) -> Result<String, ()> {
    let inner = s
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .ok_or(())?;
    let mut chars = inner.chars();
    let mut result = String::new();
    while let Some(c) = chars.next() {
        if c == '"' {
            return Err(());
        }
        if c != '\\' {
            result.push(c);
            continue;
        }
        let escape = chars.next().ok_or(())?;
        let c = match escape {
            '0' => '\0',
            'a' => '\u{7}',
            'b' => '\u{8}',
            't' | '\t' => '\t',
            'n' => '\n',
            'v' => '\u{b}',
            'f' => '\u{c}',
            'r' => '\r',
            'e' => '\u{1b}',
            ' ' => ' ',
            '"' => '"',
            '/' => '/',
            '\\' => '\\',
            'N' => '\u{85}',
            '_' => '\u{a0}',
            'L' => '\u{2028}',
            'P' => '\u{2029}',
            'x' | 'u' | 'U' => {
                let count = match escape {
                    'x' => 2,
                    'u' => 4,
                    _ => 8,
                };
                let digits: String = chars.by_ref().take(count).collect();
                if digits.len() != count {
                    return Err(());
                }
                char::from_u32(u32::from_str_radix(&digits, 16).map_err(|_| ())?).ok_or(())?
            }
            _ => return Err(()),
        };
        result.push(c);
    }
    Ok(result)
}
fn scalar(s: &str) -> Result<Node, ()> {
    if s.is_empty() {
        return Err(());
    }
    let v = if s.starts_with('"') {
        Value::String(double_quoted(s)?)
    } else if s.starts_with('\'') {
        let inner = s
            .strip_prefix('\'')
            .and_then(|x| x.strip_suffix('\''))
            .ok_or(())?;
        let mut chars = inner.chars();
        let mut out = String::new();
        while let Some(c) = chars.next() {
            if c == '\'' && chars.next() != Some('\'') {
                return Err(());
            }
            out.push(c);
        }
        Value::String(out)
    } else if s.starts_with(['&', '*', '!', '{', '}', '[', ']', '%', '@', '`']) || s.contains(": ")
    {
        return Err(());
    } else {
        match s {
            "null" | "Null" | "NULL" | "~" => Value::Null,
            "true" | "True" | "TRUE" => json!(true),
            "false" | "False" | "FALSE" => json!(false),
            _ => {
                if let Some(n) = s
                    .strip_prefix("0x")
                    .and_then(|v| i64::from_str_radix(v, 16).ok())
                    .or_else(|| {
                        s.strip_prefix("0o")
                            .and_then(|v| i64::from_str_radix(v, 8).ok())
                    })
                {
                    json!(n)
                } else if let Ok(n) = s.parse::<i64>() {
                    json!(n)
                } else if let Ok(n) = s.parse::<f64>() {
                    serde_json::Number::from_f64(n)
                        .map_or(Value::String(s.to_owned()), Value::Number)
                } else {
                    json!(s)
                }
            }
        }
    };
    Ok(if v.is_null() {
        Node::Null
    } else {
        Node::Scalar(v)
    })
}
fn short(s: &str, max: usize) -> bool {
    s.encode_utf16().count() <= max && !s.chars().any(|c| c <= '\u{1f}' || c == '\u{7f}')
}
fn finite_number(value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() {
        return false;
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0o", 8),
        ("0O", 8),
        ("0b", 2),
        ("0B", 2),
    ] {
        if let Some(digits) = value.strip_prefix(prefix) {
            return !digits.is_empty() && digits.chars().all(|c| c.is_digit(radix));
        }
    }
    value.parse::<f64>().is_ok_and(f64::is_finite)
}
fn forbidden_syntax(value: &str) -> bool {
    let mut quote = '\0';
    let mut escaped = false;
    let mut previous = ' ';
    let mut brackets = 0_usize;
    for c in value.chars() {
        if quote == '"' && c == '\\' && !escaped {
            escaped = true;
            continue;
        }
        if !escaped && (c == '\'' || c == '"') {
            if quote == '\0' {
                quote = c;
            } else if quote == c {
                quote = '\0';
            }
        }
        if quote == '\0'
            && (previous.is_whitespace() || "[,".contains(previous))
            && "&*!".contains(c)
        {
            return true;
        }
        if quote == '\0' && (c == '[' || c == '{') {
            brackets += 1;
        }
        if quote == '\0' && (c == ']' || c == '}') {
            let Some(next) = brackets.checked_sub(1) else {
                return true;
            };
            brackets = next;
        }
        previous = c;
        escaped = false;
    }
    quote != '\0' || brackets != 0
}
fn validate(on: Node) -> Result<Option<Vec<Value>>, ()> {
    if on.str() == Some("workflow_dispatch")
        || matches!(&on, Node::Seq(xs) if xs.iter().any(|x| x.str() == Some("workflow_dispatch")))
    {
        return Ok(Some(vec![]));
    }
    let Some(dispatch) = on.get("workflow_dispatch") else {
        return Ok(None);
    };
    if matches!(dispatch, Node::Null) {
        return Ok(Some(vec![]));
    }
    if !matches!(dispatch, Node::Map(_)) {
        return Err(());
    }
    let Some(inputs) = dispatch.get("inputs") else {
        return Ok(Some(vec![]));
    };
    if matches!(inputs, Node::Null) {
        return Ok(Some(vec![]));
    }
    let Node::Map(fields) = inputs else {
        return Err(());
    };
    if fields.len() > 10 {
        return Err(());
    }
    let mut out = Vec::new();
    for (name, raw) in fields {
        if name.len() > 100
            || !name
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            || !matches!(raw, Node::Map(_))
        {
            return Err(());
        }
        let kind = match raw.get("type") {
            None => "string",
            Some(v) => v.str().ok_or(())?,
        };
        if !["string", "boolean", "choice", "number", "environment"].contains(&kind) {
            return Err(());
        }
        let description = match raw.get("description") {
            None => "",
            Some(v) => v.str().filter(|v| short(v, 512)).ok_or(())?,
        };
        let required = match raw.get("required") {
            None => false,
            Some(Node::Scalar(Value::Bool(b))) => *b,
            _ => return Err(()),
        };
        let options = match raw.get("options") {
            None if kind != "choice" => None,
            Some(Node::Seq(xs)) if kind == "choice" && !xs.is_empty() && xs.len() <= 50 => {
                let mut found = HashSet::new();
                let mut options = Vec::new();
                for x in xs {
                    let s = x
                        .str()
                        .filter(|s| !s.is_empty() && short(s, 256))
                        .ok_or(())?;
                    if !found.insert(s) {
                        return Err(());
                    }
                    options.push(s);
                }
                Some(options)
            }
            _ => return Err(()),
        };
        let default = match raw.get("default") {
            None | Some(Node::Null) => None,
            Some(Node::Scalar(Value::String(s))) => Some(s.clone()),
            Some(Node::Scalar(v @ (Value::Bool(_) | Value::Number(_)))) => Some(v.to_string()),
            _ => return Err(()),
        };
        if let Some(v) = &default
            && (!short(v, 1024)
                || (!v.is_empty()
                    && ((kind == "boolean" && v != "true" && v != "false")
                        || (kind == "choice"
                            && !options.as_ref().is_some_and(|xs| xs.contains(&v.as_str())))
                        || (kind == "number" && !finite_number(v)))))
        {
            return Err(());
        }
        let mut row =
            json!({"name":name,"description":description,"type":kind,"required":required});
        if let Some(v) = default {
            row["defaultValue"] = json!(v);
        }
        if let Some(v) = options {
            row["options"] = json!(v);
        }
        out.push(row);
    }
    Ok(Some(out))
}
pub(super) fn parse(source: &str) -> Result<Option<Vec<Value>>, ()> {
    if source.len() > 65536 {
        return Err(());
    }
    let mut lines = Vec::new();
    let mut levels: Vec<(usize, HashSet<String>)> = Vec::new();
    let mut literal_indent: Option<usize> = None;
    let mut document_nodes = 0_usize;
    let mut top_keys = HashSet::new();
    let mut on_start = None;
    let mut on_end = 0;
    for raw in source.lines() {
        if raw.starts_with('\t') || raw.contains('\0') {
            return Err(());
        }
        let indent = raw.len() - raw.trim_start_matches(' ').len();
        let text = raw[indent..].trim_end();
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        if text == "---" && indent == 0 && lines.is_empty() {
            // A document start marker is allowed only once, before the document.
            if !top_keys.insert("\0document-start".to_owned()) {
                return Err(());
            }
            continue;
        }
        if literal_indent.is_some_and(|base| indent > base) {
            lines.push(Line { indent, text });
            continue;
        }
        literal_indent = None;
        document_nodes =
            document_nodes.saturating_add(4 + text.bytes().filter(|b| *b == b',').count() * 2);
        if document_nodes > 4096 {
            return Err(());
        }
        while levels.last().is_some_and(|(depth, _)| *depth > indent) {
            levels.pop();
        }
        let sequence = text.starts_with("- ");
        if sequence {
            while levels.last().is_some_and(|(depth, _)| *depth >= indent) {
                levels.pop();
            }
        }
        let mapping = text.strip_prefix("- ").unwrap_or(text);
        if let Ok((key, value)) = split_pair(mapping) {
            let key = parse_key(key)?;
            let level = indent + usize::from(sequence);
            if levels.last().is_none_or(|(depth, _)| *depth < level) {
                levels.push((level, HashSet::new()));
            }
            if levels.len() > 16 || !levels.last_mut().ok_or(())?.1.insert(key) {
                return Err(());
            }
            let value = strip_comment(value).trim();
            if forbidden_syntax(value) {
                return Err(());
            }
            if value.starts_with('|') || value.starts_with('>') {
                literal_indent = Some(indent);
            } else if value.starts_with('[') || value.starts_with('{') {
                let mut nodes = 0;
                flow(value, 0, &mut nodes)?;
            } else if !value.is_empty() {
                scalar(value)?;
            }
        } else if !sequence || forbidden_syntax(mapping) {
            return Err(());
        } else if mapping.starts_with('[') || mapping.starts_with('{') {
            let mut nodes = 0;
            flow(strip_comment(mapping).trim(), 0, &mut nodes)?;
        }
        if text == "---" || text == "..." || text.starts_with('%') {
            return Err(());
        }
        if indent == 0 {
            let (key, _) = split_pair(text)?;
            let key = parse_key(key)?;
            if !top_keys.insert(key.clone()) {
                return Err(());
            }
            if on_start.is_some() && on_end == 0 {
                on_end = lines.len();
            }
            if key == "on" {
                on_start = Some(lines.len());
            }
        }
        lines.push(Line { indent, text });
        if lines.len() > 4096 {
            return Err(());
        }
    }
    let Some(start) = on_start else {
        return Ok(None);
    };
    if on_end == 0 {
        on_end = lines.len();
    }
    let (_, value) = split_pair(lines[start].text)?;
    let mut parser = Parser {
        lines: lines[start + 1..on_end]
            .iter()
            .map(|l| Line {
                indent: l.indent,
                text: l.text,
            })
            .collect(),
        at: 0,
        nodes: 1,
    };
    let parsed = parser.value(value, 0, 1)?;
    if parser.at != parser.lines.len() {
        return Err(());
    }
    validate(parsed)
}

/// `parseDispatchWorkflow` for a document already read as strict JSON (YAML 1.2 includes JSON):
/// the top level must be a mapping, then the same `on` rules as the YAML path.
pub(super) fn validate_json(document: &Value) -> Result<Option<Vec<Value>>, ()> {
    fn node(value: &Value) -> Node {
        match value {
            Value::Null => Node::Null,
            Value::Object(map) => {
                Node::Map(map.iter().map(|(k, v)| (k.clone(), node(v))).collect())
            }
            Value::Array(items) => Node::Seq(items.iter().map(node).collect()),
            other => Node::Scalar(other.clone()),
        }
    }
    let object = document.as_object().ok_or(())?;
    validate(object.get("on").map_or(Node::Null, node))
}

#[cfg(test)]
mod tests {
    use super::parse;
    use serde_json::json;
    #[test]
    fn matches_helper_dispatch_examples() {
        assert_eq!(
            parse(
                "on:\n  workflow_dispatch:\n    inputs:\n      foo:\n        description: \"hello\\x20world\"\n"
            ),
            Ok(Some(vec![
                json!({"name":"foo","description":"hello world","type":"string","required":false})
            ]))
        );
        assert_eq!(
            parse(
                "on:\n  workflow_dispatch:\n    inputs:\n      target:\n        type: choice\n        options:\n        - dev\n        - prod\n"
            ),
            Ok(Some(vec![
                json!({"name":"target","description":"","type":"choice","required":false,"options":["dev","prod"]})
            ]))
        );
        assert_eq!(parse("---\non: workflow_dispatch\n"), Ok(Some(vec![])));
        assert_eq!(
            parse(
                "on:\n  workflow_dispatch:\n    inputs:\n      x:\n        type: number\n        default: 0x10\n"
            ),
            Ok(Some(vec![
                json!({"name":"x","description":"","type":"number","required":false,"defaultValue":"16"})
            ]))
        );
        assert_eq!(parse("on: workflow_dispatch\n"), Ok(Some(vec![])));
        assert_eq!(parse("on: [push, workflow_dispatch]\n"), Ok(Some(vec![])));
        assert_eq!(
            parse(
                "on:\n  workflow_dispatch:\n    inputs:\n      foo:\n        type: boolean\n        default: true\n"
            ),
            Ok(Some(vec![
                json!({"name":"foo","description":"","type":"boolean","required":false,"defaultValue":"true"})
            ]))
        );
        assert!(parse("on:\n  workflow_dispatch:\n    inputs:\n      foo:\n        type: choice\n        options: [a, a]\n").is_err());
        assert_eq!(
            parse(
                "on:\n  workflow_dispatch:\n    inputs:\n      foo:\n        description: |-\n          hello: world\n"
            ),
            Ok(Some(vec![
                json!({"name":"foo","description":"hello: world","type":"string","required":false})
            ]))
        );
    }

    #[test]
    fn rejects_invalid_document_outside_on_subtree() {
        assert!(parse("on: workflow_dispatch\njobs:\n  x: &anchor value\n  y: *anchor\n").is_err());
        assert!(parse("on: workflow_dispatch\njobs:\n  x: one\n  x: two\n").is_err());
    }
}

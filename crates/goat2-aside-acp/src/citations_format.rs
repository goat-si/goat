//! Citation URL catalog, XML attribute parser, and safe Markdown link formatting helpers.

use std::collections::HashMap;

use serde_json::Value;
use url::Url;

const MAX_CATALOG_ENTRIES: usize = 256;
const MAX_JSON_DEPTH: usize = 8;
const MAX_URL_BYTES: usize = 2048;
const MAX_REF_ID_BYTES: usize = 128;
const MAX_EMBEDDED_JSON_BYTES: usize = 512 * 1024;

/// Per-turn catalog mapping citation reference IDs to validated `http(s)://` URLs.
#[derive(Debug, Default, Clone)]
pub(crate) struct CitationCatalog {
    urls: HashMap<String, String>,
}

impl CitationCatalog {
    /// Inspect a JSON payload (e.g. `toolResult` or `assistant` message) for safe ref-ID -> URL
    /// pairs, including JSON encoded inside `content[].text`.
    pub(crate) fn ingest_value(&mut self, value: &Value) {
        self.walk_value(value, 0);
    }

    /// Resolve the first matching ref ID in a comma/whitespace-separated `refs` list.
    pub(crate) fn resolve_refs(&self, refs: &str) -> Option<&str> {
        for raw_id in refs.split(|c: char| c == ',' || c.is_ascii_whitespace()) {
            let id = raw_id.trim();
            if id.is_empty() {
                continue;
            }
            if let Some(url) = self.urls.get(id) {
                return Some(url.as_str());
            }
        }
        None
    }

    fn insert(&mut self, id: &str, raw_url: &str) {
        if self.urls.len() >= MAX_CATALOG_ENTRIES {
            return;
        }
        let Some(clean_id) = sanitize_ref_id(id) else {
            return;
        };
        let Some(clean_url) = validate_http_url(raw_url) else {
            return;
        };
        self.urls.entry(clean_id.to_owned()).or_insert(clean_url);
    }

    fn walk_value(&mut self, value: &Value, depth: usize) {
        if depth > MAX_JSON_DEPTH || self.urls.len() >= MAX_CATALOG_ENTRIES {
            return;
        }
        match value {
            Value::Array(items) => {
                for item in items {
                    self.walk_value(item, depth + 1);
                }
            }
            Value::Object(map) => {
                let id = ["id", "ref", "refId", "citationId", "sourceId", "key"]
                    .iter()
                    .find_map(|k| map.get(*k).and_then(Value::as_str));
                let url = ["url", "href", "uri", "link", "sourceUrl"]
                    .iter()
                    .find_map(|k| map.get(*k).and_then(Value::as_str));
                if let (Some(id), Some(url)) = (id, url) {
                    self.insert(id, url);
                }

                // Map-shaped citation dictionaries: `{ "citations": { "<id>": "https://..." | { "url": "..." } } }`.
                for container_key in ["citations", "sources", "references", "refs"] {
                    if let Some(Value::Object(entries)) = map.get(container_key) {
                        for (entry_key, entry_val) in entries {
                            if let Some(raw_url) = entry_val.as_str() {
                                self.insert(entry_key, raw_url);
                            } else if let Some(raw_url) = entry_val.as_object().and_then(|o| {
                                ["url", "href", "uri", "link", "sourceUrl"]
                                    .iter()
                                    .find_map(|k| o.get(*k).and_then(Value::as_str))
                            }) {
                                self.insert(entry_key, raw_url);
                            }
                        }
                    }
                }

                // Search/browse tool results often serialize JSON into `content[].text`.
                if let Some(text) = map.get("text").and_then(Value::as_str) {
                    let trimmed = text.trim();
                    if trimmed.len() <= MAX_EMBEDDED_JSON_BYTES
                        && (trimmed.starts_with('{') || trimmed.starts_with('['))
                        && let Ok(parsed) = serde_json::from_str::<Value>(trimmed)
                    {
                        self.walk_value(&parsed, depth + 1);
                    }
                }

                for child in map.values() {
                    if child.is_object() || child.is_array() {
                        self.walk_value(child, depth + 1);
                    }
                }
            }
            _ => {}
        }
    }
}

pub(super) fn sanitize_ref_id(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_REF_ID_BYTES
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == ',')
    {
        return None;
    }
    Some(trimmed)
}

pub(super) fn validate_http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_URL_BYTES || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
        return None;
    }
    Some(parsed.as_str().to_owned())
}

/// Parse simple `key="value"`, `key='value'`, or `key=value` XML attributes.
pub(super) fn parse_tag_attributes(attrs: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = attrs.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let key_start = i;
        while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-' | b':'))
        {
            i += 1;
        }
        if i == key_start {
            i += 1;
            continue;
        }
        let key = attrs[key_start..i].to_owned();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i) != Some(&b'=') {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let val = if matches!(bytes[i], b'"' | b'\'') {
            let q = bytes[i];
            i += 1;
            let val_start = i;
            while i < bytes.len() && bytes[i] != q {
                i += 1;
            }
            let v = attrs[val_start..i].to_owned();
            if i < bytes.len() {
                i += 1;
            }
            v
        } else {
            let val_start = i;
            while i < bytes.len()
                && !bytes[i].is_ascii_whitespace()
                && !matches!(bytes[i], b'>' | b'/')
            {
                i += 1;
            }
            attrs[val_start..i].to_owned()
        };
        out.push((key, val));
    }
    out
}

pub(super) fn inner_has_nested_link(inner: &str) -> bool {
    let lower = inner.to_ascii_lowercase();
    lower.contains("](")
        || lower.contains("http://")
        || lower.contains("https://")
        || lower.contains("<a ")
        || lower.contains("<a\t")
}

/// Format `inner` as a safe Markdown link `[inner](url)` when possible, falling back to plain
/// `inner` if wrapping could break Markdown syntax or create a nested link.
pub(super) fn format_citation_link(inner: &str, url: &str) -> String {
    let trimmed = inner.trim();
    if trimmed.is_empty()
        || trimmed.contains(['\n', '\r'])
        || inner_has_nested_link(trimmed)
        || !has_balanced_inline_backticks(trimmed)
    {
        return inner.to_owned();
    }
    let Some(start) = inner.find(trimmed) else {
        return inner.to_owned();
    };
    let end = start + trimmed.len();
    let leading = &inner[..start];
    let trailing = &inner[end..];

    let escaped_label = escape_markdown_link_label(trimmed);
    let escaped_url = escape_markdown_link_url(url);
    format!("{leading}[{escaped_label}]({escaped_url}){trailing}")
}

fn has_balanced_inline_backticks(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut open_ticks: Option<usize> = None;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let run = i - start;
            match open_ticks {
                None => open_ticks = Some(run),
                Some(n) if n == run => open_ticks = None,
                Some(_) => {}
            }
        } else {
            i += 1;
        }
    }
    open_ticks.is_none()
}

/// Escape `[` and `]` in a Markdown link label outside inline code spans.
fn escape_markdown_link_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len() + 4);
    let mut chars = label.chars().peekable();
    let mut open_ticks: Option<usize> = None;
    let mut trailing_slashes = 0usize;

    while let Some(ch) = chars.next() {
        if ch == '`' {
            let mut run = 1;
            while chars.peek() == Some(&'`') {
                chars.next();
                run += 1;
            }
            for _ in 0..run {
                out.push('`');
            }
            match open_ticks {
                None => open_ticks = Some(run),
                Some(n) if n == run => open_ticks = None,
                Some(_) => {}
            }
            trailing_slashes = 0;
            continue;
        }
        if open_ticks.is_some() {
            out.push(ch);
            continue;
        }
        if matches!(ch, '[' | ']') && trailing_slashes.is_multiple_of(2) {
            out.push('\\');
        }
        out.push(ch);
        if ch == '\\' {
            trailing_slashes += 1;
        } else {
            trailing_slashes = 0;
        }
    }
    if open_ticks.is_none() && !trailing_slashes.is_multiple_of(2) {
        out.push('\\');
    }
    out
}

/// Percent-encode Markdown link destination delimiters so `(` / `)` / `<` / `>` / `\` / spaces
/// cannot break `[label](url)`.
fn escape_markdown_link_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for ch in url.chars() {
        match ch {
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            '\\' => out.push_str("%5C"),
            ' ' => out.push_str("%20"),
            _ => out.push(ch),
        }
    }
    out
}

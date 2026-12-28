//! What a problem report replaces before it leaves the host: private literals, secrets, URL parameters, device, network, chat
//! and person ids, emails and home paths. Every step takes time linear in the text.

use std::cell::RefCell;
use std::collections::HashSet;

use goat2_secret_redaction::identifiers::singular;
use goat2_secret_redaction::{
    FieldAttributes, Pseudonyms, is_sensitive_field, redact_live_values, replacement,
};
use serde_json::{Map, Value};

use crate::problem_report::{PrivateLiterals, ProblemReportInput, RedactionSummary};

/// Minimum length of a private literal needle (shorter literals risk mangling normal words).
const MIN_PRIVATE_LITERAL_LEN: usize = 4;

const REDACTED_SECRET: &str = "[REDACTED]";
const REDACTED_PRIVATE: &str = "[REDACTED_PRIVATE]";
const REDACTED_PATH: &str = "[REDACTED_PATH]";
const REDACTED_EMAIL: &str = "[REDACTED_EMAIL]";
const REDACTED_URL_PARAMS: &str = "?[REDACTED_QUERY]";

/// Replaces private values in the texts of one report.
pub(crate) struct Scrubber {
    path_needles: Vec<String>,
    id_needles: Vec<String>,
    /// One numbering for the whole report, so a reader can follow a phone or a chat through it.
    identifiers: RefCell<Pseudonyms>,
}

impl Scrubber {
    pub(crate) fn new(literals: &PrivateLiterals) -> Self {
        let mut path_set = HashSet::new();
        for raw in &literals.paths {
            let trimmed = raw.trim().trim_end_matches(['/', '\\']);
            for variant in path_variants(trimmed) {
                if valid_needle(&variant) {
                    path_set.insert(variant);
                }
            }
        }
        let mut path_needles: Vec<String> = path_set.into_iter().collect();
        path_needles.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));

        let mut id_set = HashSet::new();
        for raw in &literals.identifiers {
            let trimmed = raw.trim();
            if valid_needle(trimmed) && !path_needles.iter().any(|p| p == trimmed) {
                id_set.insert(trimmed.to_owned());
            }
        }
        let mut id_needles: Vec<String> = id_set.into_iter().collect();
        id_needles.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));

        Self {
            path_needles,
            id_needles,
            identifiers: RefCell::default(),
        }
    }

    /// Reads everything the report will hold, so an id that is only explained later is found everywhere.
    pub(crate) fn learn(&self, input: &ProblemReportInput) {
        let mut identifiers = self.identifiers.borrow_mut();
        identifiers.learn(&input.request.summary);
        if let Some(diagnostics) = &input.diagnostics {
            identifiers.learn_json(diagnostics);
        }
        for reason in input
            .thread_outline
            .iter()
            .flat_map(|o| &o.recent_stop_reasons)
        {
            identifiers.learn(reason);
        }
        for turn in &input.transcript_turns {
            identifiers.learn(&turn.text);
        }
    }

    /// Replaces the exact private literals (paths with both '/' and '\' variants, then identifiers).
    fn scrub_literals(&self, input: &str, counts: &mut RedactionSummary) -> String {
        let mut text = input.to_owned();
        for needle in &self.path_needles {
            let replaced = replace_exact(&text, needle, REDACTED_PATH);
            if replaced.1 > 0 {
                counts.private_context += replaced.1;
                text = replaced.0;
            }
        }
        for needle in &self.id_needles {
            let replaced = replace_exact(&text, needle, REDACTED_PRIVATE);
            if replaced.1 > 0 {
                counts.private_context += replaced.1;
                text = replaced.0;
            }
        }
        text
    }

    pub(crate) fn scrub_text(&self, input: &str, counts: &mut RedactionSummary) -> String {
        // 1. Exact private literals.
        let mut text = self.scrub_literals(input, counts);
        // 2. Shared secret-redaction ruleset (diagnostic profile). Commit ids stay, and old UDIDs wait for step 4.
        let secret_scrubbed = self.identifiers.borrow_mut().redact_diagnostic(&text);
        if secret_scrubbed != text {
            counts.secrets += 1;
            text = secret_scrubbed;
        }
        // 3. Linear-time http(s) URL query/fragment scrubber.
        let (url_scrubbed, url_hits) = scrub_http_url_queries(&text);
        if url_hits > 0 {
            counts.urls += url_hits;
            text = url_scrubbed;
        }
        // 4. Device, network, chat and person ids. Before the emails: some chat ids look like one.
        let mut identifiers = self.identifiers.borrow_mut();
        let before = identifiers.replaced();
        text = identifiers.scrub(&text);
        counts.private_context += identifiers.replaced() - before;
        drop(identifiers);
        // 5. Linear-time email scrubber.
        let (email_scrubbed, email_hits) = scrub_emails(&text);
        if email_hits > 0 {
            counts.emails += email_hits;
            text = email_scrubbed;
        }
        // 6. Linear-time OS home path scrubber (/Users/<x>, /home/<x>, C:\Users\<x>).
        let (path_scrubbed, path_hits) = scrub_os_home_paths(&text);
        if path_hits > 0 {
            counts.paths += path_hits;
            text = path_scrubbed;
        }
        text
    }

    /// The marker for a field whose name says that it holds an id, also when that is a number.
    fn scrub_id_field(&self, name: &str, value: &Value) -> Option<String> {
        self.identifiers.borrow_mut().scrub_field(name, value)
    }

    pub(crate) fn scrub_json(&self, value: Value, counts: &mut RedactionSummary) -> Value {
        match value {
            Value::Null | Value::Bool(_) | Value::Number(_) => value,
            Value::String(s) => Value::String(self.scrub_text(&s, counts)),
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .map(|item| self.scrub_json(item, counts))
                    .collect(),
            ),
            Value::Object(map) => {
                let mut out = Map::with_capacity(map.len());
                for (raw_key, raw_val) in map {
                    let sensitive = is_sensitive_field(&FieldAttributes {
                        name: Some(raw_key.clone()),
                        ..Default::default()
                    });
                    let clean_key = self.scrub_text(&raw_key, counts);
                    let clean_val = if sensitive {
                        counts.secrets += 1;
                        Value::String(REDACTED_SECRET.to_owned())
                    } else {
                        self.scrub_named(&raw_key, raw_val, counts)
                    };
                    out.insert(clean_key, clean_val);
                }
                Value::Object(out)
            }
        }
    }

    /// The value of a field, whose name says what an id or a commit is. Items of a list go by the name of the list.
    fn scrub_named(&self, name: &str, value: Value, counts: &mut RedactionSummary) -> Value {
        if let Value::Array(items) = value {
            let items = items.into_iter();
            return Value::Array(
                items
                    .map(|item| self.scrub_named(singular(name), item, counts))
                    .collect(),
            );
        }
        if let Value::String(text) = &value {
            let known = self.scrub_literals(text, &mut RedactionSummary::default());
            let unchanged = redact_live_values(&known, replacement()) == *text;
            if unchanged && self.identifiers.borrow_mut().keeps(name, text) {
                return value;
            }
        }
        if let Some(marker) = self.scrub_id_field(name, &value) {
            counts.private_context += 1;
            return Value::String(marker);
        }
        self.scrub_json(value, counts)
    }
}

fn valid_needle(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.chars().count() < MIN_PRIVATE_LITERAL_LEN {
        return false;
    }
    if trimmed == "/" || trimmed == "\\" || trimmed.chars().all(|c| c == '/' || c == '\\') {
        return false;
    }
    true
}

fn path_variants(path: &str) -> Vec<String> {
    if path.is_empty() {
        return Vec::new();
    }
    let mut out = vec![path.to_owned()];
    if path.contains('/') {
        let win = path.replace('/', "\\");
        if win != path {
            out.push(win);
        }
    }
    if path.contains('\\') {
        let posix = path.replace('\\', "/");
        if posix != path {
            out.push(posix);
        }
    }
    out
}

fn replace_exact(haystack: &str, needle: &str, replacement: &str) -> (String, usize) {
    if needle.is_empty() || !haystack.contains(needle) {
        return (haystack.to_owned(), 0);
    }
    let mut out = String::with_capacity(haystack.len());
    let mut count = 0usize;
    let mut rest = haystack;
    while let Some(idx) = rest.find(needle) {
        out.push_str(&rest[..idx]);
        out.push_str(replacement);
        count += 1;
        rest = &rest[idx + needle.len()..];
    }
    out.push_str(rest);
    (out, count)
}

fn scheme_len(bytes: &[u8]) -> Option<usize> {
    [&b"https://"[..], b"http://"]
        .into_iter()
        .find(|scheme| {
            bytes
                .get(..scheme.len())
                .is_some_and(|b| b.eq_ignore_ascii_case(scheme))
        })
        .map(<[u8]>::len)
}

/// Where a link ends: at a space or quote, and before the punctuation of the sentence around it. A comma or bracket inside
/// belongs to the link, so a parameter after it is not left behind. Another link ends it, but not inside its parameters.
fn url_end(bytes: &[u8], start: usize) -> usize {
    let pair = |b: u8| match b {
        b'(' | b')' => Some(0),
        b'[' | b']' => Some(1),
        b'{' | b'}' => Some(2),
        _ => None,
    };
    let mut open = [0i64; 3];
    let mut in_query = false;
    let mut end = start;
    while let Some(&b) = bytes.get(end) {
        if b.is_ascii_whitespace() || matches!(b, b'"' | b'<' | b'>' | b'`') {
            break;
        }
        if !in_query && end > start && scheme_len(&bytes[end..]).is_some() {
            break;
        }
        if !in_query && matches!(b, b'?' | b'#') {
            in_query = true;
            open = [0; 3];
        }
        if let Some(kind) = pair(b) {
            open[kind] += if matches!(b, b'(' | b'[' | b'{') {
                1
            } else {
                -1
            };
        }
        end += 1;
    }
    while end > start {
        match bytes[end - 1] {
            b',' | b'\'' | b'.' | b';' | b':' | b'!' => {}
            b @ (b')' | b']' | b'}') => match pair(b) {
                Some(kind) if open[kind] < 0 => open[kind] += 1,
                _ => break,
            },
            _ => break,
        }
        end -= 1;
    }
    end
}

/// Linear-time scrubber stripping `userinfo@` and `?…` / `#…` from `http://` and `https://` URLs.
fn scrub_http_url_queries(input: &str) -> (String, usize) {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut copied = 0usize;
    let mut i = 0usize;
    let mut hits = 0usize;
    while i < bytes.len() {
        let Some(scheme) = scheme_len(&bytes[i..]) else {
            i += 1;
            continue;
        };
        let start = i + scheme;
        let end = url_end(bytes, start);
        let url = &input[start..end];
        let authority = &url[..url.find(['/', '?', '#']).unwrap_or(url.len())];
        out.push_str(&input[copied..start]);
        let mut rest = 0;
        if let Some(at) = authority.rfind('@') {
            rest = at + 1;
            hits += usize::from(&authority[..at] != REDACTED_SECRET);
            out.push_str(REDACTED_SECRET);
            out.push('@');
        }
        if let Some(query) = url.find(['?', '#']) {
            out.push_str(&url[rest..query]);
            out.push_str(REDACTED_URL_PARAMS);
            hits += usize::from(&url[query..] != REDACTED_URL_PARAMS);
        } else {
            out.push_str(&url[rest..]);
        }
        copied = end;
        i = end;
    }
    out.push_str(&input[copied..]);
    (out, hits)
}

fn is_email_local_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-')
}

fn is_email_domain_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')
}

/// Linear-time email address scrubber.
fn scrub_emails(input: &str) -> (String, usize) {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut last_copied = 0usize;
    let mut i = 0usize;
    let mut hits = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'@' {
            let mut l = i;
            while l > last_copied && is_email_local_byte(bytes[l - 1]) {
                l -= 1;
            }
            let mut r = i + 1;
            while r < bytes.len() && is_email_domain_byte(bytes[r]) {
                r += 1;
            }
            while r > i + 1 && bytes[r - 1] == b'.' {
                r -= 1;
            }
            let local = &input[l..i];
            let domain = &input[i + 1..r];
            let valid_domain = domain.contains('.')
                && !domain.starts_with('.')
                && domain.rsplit_once('.').is_some_and(|(_, tld)| {
                    tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_alphabetic())
                });
            if !local.is_empty() && valid_domain {
                out.push_str(&input[last_copied..l]);
                out.push_str(REDACTED_EMAIL);
                hits += 1;
                last_copied = r;
                i = r;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&input[last_copied..]);
    (out, hits)
}

fn is_path_segment_byte(b: u8) -> bool {
    !b.is_ascii_whitespace()
        && !matches!(
            b,
            b'/' | b'\\'
                | b'"'
                | b'\''
                | b'`'
                | b'<'
                | b'>'
                | b')'
                | b']'
                | b'}'
                | b','
                | b';'
                | b':'
        )
}

/// Linear-time scrubber for OS user home prefixes (`/Users/<name>`, `/home/<name>`,
/// `C:\Users\<name>`, `C:/Users/<name>`).
fn scrub_os_home_paths(input: &str) -> (String, usize) {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut hits = 0usize;
    while i < bytes.len() {
        let rest = &input[i..];
        let prefix_len = if rest.starts_with("/Users/") {
            Some(7)
        } else if rest.starts_with("/home/") {
            Some(6)
        } else if rest.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && rest
                .as_bytes()
                .get(1..9)
                .is_some_and(|b| b == b":\\Users\\" || b == b":/Users/")
        {
            Some(9)
        } else {
            None
        };
        if let Some(plen) = prefix_len {
            let start_user = i + plen;
            let mut end_user = start_user;
            while end_user < bytes.len() && is_path_segment_byte(bytes[end_user]) {
                end_user += 1;
            }
            if end_user > start_user && &input[start_user..end_user] != "[REDACTED_USER]" {
                out.push_str(REDACTED_PATH);
                hits += 1;
                i = end_user;
                continue;
            }
        }
        let ch = rest.chars().next().expect("non-empty slice");
        out.push(ch);
        i += ch.len_utf8();
    }
    (out, hits)
}

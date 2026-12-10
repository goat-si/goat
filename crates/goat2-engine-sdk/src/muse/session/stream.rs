//! The engine helper's streaming stage for Muse deltas (apps/engine-helper/src/redact.ts `createSafeHost`,
//! `deltaHoldback: "prefix"`): a delta that ends inside a `Bearer <token>` waits until the token ends, and a very
//! long open token is replaced by `Bearer [redacted]` at once, so a token split across deltas never reaches the host
//! in pieces no rule recognises. The Rust redactor behind the translator still applies every rule and holds back
//! prefixes of known session secrets, as on the helper path.

use std::collections::HashMap;

use serde_json::{Value, json};

/// redact.ts `BEARER_HOLDBACK_MAX`.
const BEARER_HOLDBACK_MAX: usize = 256;
const BEARER: &str = "bearer";

/// `[^\s"']`: a character of a token.
fn token_char(c: char) -> bool {
    !c.is_whitespace() && c != '"' && c != '\''
}

/// JS string length (UTF-16 units).
fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn ends_with_bearer(text: &str) -> Option<usize> {
    let start = text.len().checked_sub(BEARER.len())?;
    (text.is_char_boundary(start) && text[start..].eq_ignore_ascii_case(BEARER)).then_some(start)
}

/// `/Bearer\s+([^\s"']+)$/i`: the byte index of `Bearer` and the open token, when the text ends inside one.
fn open_bearer(text: &str) -> Option<(usize, &str)> {
    let token_start = text
        .char_indices()
        .rev()
        .take_while(|(_, c)| token_char(*c))
        .last()?
        .0;
    let before = &text[..token_start];
    let trimmed = before.trim_end_matches(char::is_whitespace);
    if trimmed.len() == before.len() {
        return None;
    }
    ends_with_bearer(trimmed).map(|index| (index, &text[token_start..]))
}

/// `/Bearer(?:\s+[^\s"']*)?$/i`: where a trailing `Bearer` (with an optional open token) starts.
fn bearer_tail(text: &str) -> Option<usize> {
    let token_start = text
        .char_indices()
        .rev()
        .take_while(|(_, c)| token_char(*c))
        .last()
        .map_or(text.len(), |(index, _)| index);
    let before = &text[..token_start];
    let trimmed = before.trim_end_matches(char::is_whitespace);
    if trimmed.len() < before.len()
        && let Some(index) = ends_with_bearer(trimmed)
    {
        return Some(index);
    }
    ends_with_bearer(text)
}

/// redact.ts `bearerHoldbackStart`: hold a trailing `Bearer…`, or a trailing proper prefix of "bearer".
fn bearer_holdback_start(prefix: &str) -> usize {
    if let Some(index) = bearer_tail(prefix) {
        return index;
    }
    let lower = prefix.to_ascii_lowercase();
    for len in (1..BEARER.len().min(lower.len() + 1)).rev() {
        if lower.ends_with(&BEARER[..len]) {
            return prefix.len() - len;
        }
    }
    prefix.len()
}

/// redact.ts `secretPrefixHoldback`: the byte length of the longest tail of `text` that is a proper prefix of a
/// secret.
fn secret_prefix_holdback(text: &str, secrets: &[String]) -> usize {
    let mut hold = 0;
    for secret in secrets {
        let max = text.len().min(secret.len().saturating_sub(1));
        for len in (hold + 1..=max).rev() {
            let start = text.len() - len;
            if text.is_char_boundary(start)
                && secret.is_char_boundary(len)
                && text[start..] == secret[..len]
            {
                hold = len;
                break;
            }
        }
    }
    hold
}

struct Entry {
    turn_id: String,
    stream_kind: Option<String>,
    text: String,
    in_bearer_token: bool,
}

/// Per-item pending delta text, as `createSafeHost` keeps it.
pub(super) struct DeltaStage {
    pending: HashMap<String, Entry>,
    /// The session's exact secrets, longest first (redact.ts `orderedSecrets`).
    secrets: Vec<String>,
    /// `Math.max(BEARER_HOLDBACK_MAX, keep)`: an open token at least this long is redacted in place.
    open_bearer_threshold: usize,
}

impl DeltaStage {
    /// `keep` is the longest session secret's length minus one (UTF-16 units).
    pub(super) fn new(secrets: &[String]) -> Self {
        let keep = secrets
            .iter()
            .map(|s| js_len(s).saturating_sub(1))
            .max()
            .unwrap_or(0);
        let mut ordered: Vec<String> = secrets.iter().filter(|s| !s.is_empty()).cloned().collect();
        ordered.sort_by_key(|s| std::cmp::Reverse(js_len(s)));
        ordered.dedup();
        Self {
            pending: HashMap::new(),
            secrets: ordered,
            open_bearer_threshold: BEARER_HOLDBACK_MAX.max(keep),
        }
    }

    fn delta_event(entry: &Entry, id: &str, text: String) -> Option<Value> {
        if text.is_empty() {
            return None;
        }
        Some(match &entry.stream_kind {
            None => {
                json!({ "type": "text_delta", "turnId": entry.turn_id, "itemId": id, "text": text })
            }
            Some(kind) => json!({
                "type": "content_delta",
                "turnId": entry.turn_id,
                "itemId": id,
                "streamKind": kind,
                "text": text,
            }),
        })
    }

    /// redact.ts `flush`.
    fn flush(&mut self, id: &str, last: bool, out: &mut Vec<Value>) {
        let Some(entry) = self.pending.get_mut(id) else {
            return;
        };
        if !last
            && let Some((index, token)) = open_bearer(&entry.text)
            && js_len(token) >= self.open_bearer_threshold
        {
            let text = format!("{}Bearer [redacted]", &entry.text[..index]);
            entry.text.clear();
            entry.in_bearer_token = true;
            out.extend(Self::delta_event(entry, id, text));
            return;
        }
        let mut limit = entry.text.len();
        if !last {
            // "prefix" holdback: keep the longest tail that starts a known secret, then pull the cut back
            // before any secret or Bearer that would straddle it.
            limit -= secret_prefix_holdback(&entry.text, &self.secrets);
            loop {
                let mut adjusted = false;
                for secret in &self.secrets {
                    let mut from = limit.saturating_sub(secret.len().saturating_sub(1));
                    while !entry.text.is_char_boundary(from) {
                        from -= 1;
                    }
                    if let Some(found) = entry.text[from..].find(secret.as_str()) {
                        let index = from + found;
                        if index < limit && index + secret.len() > limit {
                            limit = index;
                            adjusted = true;
                        }
                    }
                }
                let start = bearer_holdback_start(&entry.text[..limit]);
                if start < limit {
                    limit = start;
                    adjusted = true;
                }
                if !adjusted {
                    break;
                }
            }
        }
        let rest = entry.text.split_off(limit);
        let prefix = std::mem::replace(&mut entry.text, rest);
        out.extend(Self::delta_event(entry, id, prefix));
        if last {
            self.pending.remove(id);
        }
    }

    /// One delta event in: whatever may go out now.
    fn push_delta(&mut self, event: &Value, out: &mut Vec<Value>) {
        let field = |key: &str| {
            event
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let (turn_id, id, text) = (field("turnId"), field("itemId"), field("text"));
        let kind = event
            .get("streamKind")
            .and_then(Value::as_str)
            .map(str::to_string);
        if self
            .pending
            .get(&id)
            .is_some_and(|existing| existing.stream_kind != kind || existing.turn_id != turn_id)
        {
            self.flush(&id, true, out);
        }
        let entry = self.pending.entry(id.clone()).or_insert_with(|| Entry {
            turn_id,
            stream_kind: kind,
            text: String::new(),
            in_bearer_token: false,
        });
        let mut incoming = text.as_str();
        if entry.in_bearer_token {
            let consumed = incoming
                .find(|c: char| !token_char(c))
                .unwrap_or(incoming.len());
            incoming = &incoming[consumed..];
            if incoming.is_empty() {
                return;
            }
            entry.in_bearer_token = false;
        }
        entry.text.push_str(incoming);
        self.flush(&id, false, out);
    }

    /// `createSafeHost.emit`: the events to write, in order, for one session event.
    pub(super) fn apply(&mut self, event: Value) -> Vec<Value> {
        let mut out = Vec::with_capacity(1);
        match event.get("type").and_then(Value::as_str) {
            Some("text_delta" | "content_delta") => {
                self.push_delta(&event, &mut out);
                return out;
            }
            Some("item_completed") => {
                let id = event
                    .get("item")
                    .and_then(|i| i.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                self.flush(&id, true, &mut out);
            }
            Some("turn_finished" | "exited") => self.flush_all(&mut out),
            _ => {}
        }
        out.push(event);
        out
    }

    /// `flushItem`: the item stopped streaming.
    pub(super) fn flush_item(&mut self, id: &str) -> Vec<Value> {
        let mut out = Vec::new();
        self.flush(id, true, &mut out);
        out
    }

    fn flush_all(&mut self, out: &mut Vec<Value>) {
        let ids: Vec<String> = self.pending.keys().cloned().collect();
        for id in ids {
            self.flush(&id, true, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delta(text: &str) -> Value {
        json!({ "type": "text_delta", "turnId": "t", "itemId": "t:m", "text": text })
    }

    fn texts(events: &[Value]) -> Vec<String> {
        events
            .iter()
            .filter_map(|e| e["text"].as_str().map(str::to_string))
            .collect()
    }

    #[test]
    fn patterns_match_the_helper_regexes() {
        assert_eq!(open_bearer("x Bearer abc"), Some((2, "abc")));
        assert_eq!(open_bearer("x BEARER\tabc"), Some((2, "abc")));
        assert_eq!(open_bearer("Bearer abc "), None);
        assert_eq!(open_bearer("Bearerabc"), None);
        assert_eq!(bearer_tail("say Bearer"), Some(4));
        assert_eq!(bearer_tail("say Bearer  "), Some(4));
        assert_eq!(bearer_tail("say Bearer ab"), Some(4));
        assert_eq!(bearer_tail("say Bearer ab cd"), None);
        assert_eq!(bearer_holdback_start("ok Bea"), 3);
        assert_eq!(bearer_holdback_start("ok b"), 3);
        assert_eq!(bearer_holdback_start("ok"), 2);
    }

    #[test]
    fn a_token_split_across_deltas_goes_out_whole() {
        let mut stage = DeltaStage::new(&[]);
        assert_eq!(texts(&stage.apply(delta("use Bea"))), ["use "]);
        assert!(texts(&stage.apply(delta("rer abc"))).is_empty());
        assert!(texts(&stage.apply(delta("defgh"))).is_empty());
        assert_eq!(
            texts(&stage.apply(delta(" done"))),
            ["Bearer abcdefgh done"]
        );
    }

    #[test]
    fn a_long_open_token_is_redacted_in_place_and_its_rest_dropped() {
        let mut stage = DeltaStage::new(&[]);
        let token = "x".repeat(BEARER_HOLDBACK_MAX);
        assert_eq!(
            texts(&stage.apply(delta(&format!("a Bearer {token}")))),
            ["a Bearer [redacted]"]
        );
        assert!(texts(&stage.apply(delta("yyyy"))).is_empty());
        assert_eq!(texts(&stage.apply(delta("zz tail"))), [" tail"]);
    }

    #[test]
    fn completion_and_turn_end_flush_what_is_held() {
        let mut stage = DeltaStage::new(&[]);
        assert_eq!(texts(&stage.apply(delta("key Bearer ab"))), ["key "]);
        let out = stage
            .apply(json!({ "type": "item_completed", "turnId": "t", "item": { "id": "t:m" } }));
        assert_eq!(texts(&out), ["Bearer ab"]);
        assert_eq!(
            out.last().and_then(|e| e["type"].as_str()),
            Some("item_completed")
        );
        stage.apply(delta("Bear"));
        let out = stage.apply(
            json!({ "type": "turn_finished", "turnId": "t", "outcome": { "type": "done" } }),
        );
        assert_eq!(texts(&out), ["Bear"]);
        stage.apply(delta("Be"));
        assert_eq!(texts(&stage.flush_item("t:m")), ["Be"]);
    }

    #[test]
    fn known_secret_prefixes_wait_and_overlapping_secrets_go_out_whole() {
        let mut stage = DeltaStage::new(&["abcdefgh".into(), "abcdefghSECRET".into()]);
        assert_eq!(texts(&stage.apply(delta("x abcdefgh"))), ["x "]);
        assert_eq!(texts(&stage.apply(delta("SECRET y"))), ["abcdefghSECRET y"]);
        assert_eq!(texts(&stage.apply(delta("q abcd"))), ["q "]);
        assert_eq!(texts(&stage.apply(delta("efgh!"))), ["abcdefgh!"]);
    }

    #[test]
    fn a_long_session_secret_raises_the_inline_threshold() {
        let stage = DeltaStage::new(&["s".repeat(400)]);
        assert_eq!(stage.open_bearer_threshold, 399);
    }
}

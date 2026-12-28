//! Reads the messages in a server's answer before the engine does: takes out the requests the host answers, tools set to
//! Blocked and the long form of a large tool list, and notices an answer that says the sign-in is no longer good.

use std::borrow::Cow;

use goat2_acp_mcp_bridge::tool_catalog::{self, Shortened};
use goat2_host_ports::connectors::scope::strip_blocked_tools_from_body;
use serde_json::{Value, json};
use tokio::task::AbortHandle;

use super::host_call::HostCall;
use super::server_requests::{self, EngineRequest, SignInNeed};
use super::tool_lists::LostCall;

/// Splits a server-sent-event stream into whole events. A line ends with \r\n, \n or \r, as the format says, and an empty
/// line ends an event.
#[derive(Default)]
pub(super) struct EventReader {
    pending: String,
    /// Where the first line not looked at yet starts.
    line_start: usize,
}

impl EventReader {
    pub(super) fn push(&mut self, text: &str) {
        self.pending.push_str(text);
    }

    /// The next whole event with its line ends.
    pub(super) fn next_event(&mut self) -> Option<String> {
        let bytes = self.pending.as_bytes();
        let mut at = self.line_start;
        while at < bytes.len() {
            let end = match bytes[at] {
                b'\n' => at + 1,
                // Whether \n follows is known with the next chunk.
                b'\r' if at + 1 == bytes.len() => return None,
                b'\r' if bytes[at + 1] == b'\n' => at + 2,
                b'\r' => at + 1,
                _ => {
                    at += 1;
                    continue;
                }
            };
            if at == self.line_start {
                self.line_start = 0;
                return Some(self.pending.drain(..end).collect());
            }
            self.line_start = end;
            at = end;
        }
        None
    }

    /// What is left when the stream ends.
    pub(super) fn rest(&mut self) -> String {
        self.line_start = 0;
        std::mem::take(&mut self.pending)
    }
}

/// The value of every line of event with this field name.
fn field_values<'a>(event: &'a str, field: &'a str) -> impl Iterator<Item = &'a str> {
    event
        .trim_start_matches('\u{feff}')
        .split(['\r', '\n'])
        .filter_map(move |line| {
            let rest = line.strip_prefix(field)?;
            if rest.is_empty() {
                return Some("");
            }
            let value = rest.strip_prefix(':')?;
            Some(value.strip_prefix(' ').unwrap_or(value))
        })
}

/// The data of an event, None when it has none.
pub(super) fn event_data(event: &str) -> Option<String> {
    let lines: Vec<&str> = field_values(event, "data").collect();
    // split gives an empty piece inside \r\n, which has no field name and is not counted.
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Characters some readers also take for the end of a line. The format does not, so they must not go on as they are: what
/// follows one could be a line of its own there.
const ODD_LINE_ENDS: [char; 8] = [
    '\u{b}', '\u{c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}', '\u{2029}',
];

/// JSON text with those characters as escapes. They only stand inside strings, where an escape means the same.
pub(super) fn escape_line_ends(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        if ODD_LINE_ENDS.contains(&c) {
            out.push_str(&format!("\\u{:04x}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// Replaces half of a surrogate pair, which a server writes when it cuts a text inside an emoji. JavaScript reads it and
/// GOAT's parser does not. Everything after this reads the repaired text only.
fn repair_surrogates(json: &str) -> Cow<'_, str> {
    let bytes = json.as_bytes();
    let unit = |at: usize| -> Option<u16> {
        let digits = bytes
            .get(at..at + 6)?
            .strip_prefix(b"\\u")
            .filter(|d| d.iter().all(u8::is_ascii_hexdigit))?;
        u16::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
    };
    let (mut out, mut copied, mut at) = (String::new(), 0, 0);
    while at < bytes.len() {
        if bytes[at] != b'\\' {
            at += 1;
            continue;
        }
        at += match unit(at) {
            Some(0xd800..=0xdbff) if matches!(unit(at + 6), Some(0xdc00..=0xdfff)) => 12,
            Some(0xd800..=0xdfff) => {
                out.push_str(&json[copied..at]);
                out.push_str("\\ufffd");
                copied = at + 6;
                6
            }
            Some(_) => 6,
            // An escaped character. After a backslash it is not the start of another escape.
            None => 2,
        };
    }
    if copied == 0 {
        return Cow::Borrowed(json);
    }
    out.push_str(&json[copied..]);
    Cow::Owned(out)
}

/// What becomes of a text of messages.
#[derive(Debug, PartialEq)]
enum Outcome {
    Same,
    Changed(String),
    /// Nothing in it is for the engine.
    Gone,
    /// Not JSON as GOAT reads it. Some clients read more (1e999, very deep nesting), so it never goes on.
    Unreadable,
}

/// The messages of one answer of the server, on their way to the engine.
pub(super) struct MessageFilter {
    call: HostCall,
    events: EventReader,
    /// Tools set to Blocked, when the answer is to a tools/list request.
    blocked: Vec<String>,
    /// The answer is to a message with a tools/list request: whether that is the first page of a list asked for alone.
    lists_tools: Option<bool>,
    /// The answer is to a tools/list request whose list may be shortened: whether it asked for the first page.
    short_list: Option<bool>,
    /// Requests of the engine this answer has not answered yet, by id.
    asked: Vec<Value>,
    /// A message was left out because GOAT cannot read it.
    lost: bool,
    /// Set when the engine's call may change something: what it is told when the stream ends without its answer.
    lost_call: Option<LostCall>,
    /// The server numbered an event, so the engine can take up the rest of the stream on a new one.
    resumable: bool,
    /// The host's answers that end with this stream when the engine goes away.
    answers: Vec<AbortHandle>,
}

/// The ids of the requests in a message of the engine.
pub(super) fn requests_in(message: Option<&Value>) -> Vec<Value> {
    let one = |m: &Value| {
        let id = m.get("id").filter(|id| !id.is_null())?;
        m.get("method").is_some().then(|| id.clone())
    };
    match message {
        Some(Value::Array(items)) => items.iter().filter_map(one).collect(),
        Some(message) => one(message).into_iter().collect(),
        None => Vec::new(),
    }
}

impl MessageFilter {
    pub(super) fn new(
        call: HostCall,
        asked: Vec<Value>,
        blocked: Vec<String>,
        lists_tools: Option<bool>,
        short_list: Option<bool>,
        lost_call: Option<LostCall>,
    ) -> Self {
        Self {
            asked,
            lost: false,
            lost_call,
            resumable: false,
            call,
            events: EventReader::default(),
            blocked,
            lists_tools,
            short_list,
            answers: Vec::new(),
        }
    }

    /// Takes decoded text of an event stream and returns what is ready for the engine.
    pub(super) fn push(&mut self, text: &str) -> String {
        self.events.push(text);
        let mut out = String::new();
        while let Some(event) = self.events.next_event() {
            out.push_str(&self.event(event));
        }
        out
    }

    /// The last text, when the server ended the stream. Its open requests stay: the server may take the answers on
    /// another stream.
    pub(super) fn finish(mut self) -> String {
        let rest = self.events.rest();
        let mut out = if rest.is_empty() {
            rest
        } else {
            self.event(rest)
        };
        out.push_str(&self.unanswered());
        if self.lost {
            // Without an answer the engine would wait until its own time is up.
            for id in std::mem::take(&mut self.asked) {
                let error = json!({"jsonrpc": "2.0", "id": id, "error": {
                    "code": -32603,
                    "message": "The MCP server's answer could not be read. It may have done what was asked.",
                }});
                out.push_str(&format!("\n\ndata: {error}\n\n"));
            }
        }
        self.answers.clear();
        out
    }

    /// Tells the engine that calls without an answer may have run. Empty when it can still fetch the answers: not after
    /// an unreadable message, which may have been one of them.
    fn unanswered(&mut self) -> String {
        let Some(lost) = self
            .lost_call
            .take()
            .filter(|_| self.lost || !self.resumable)
        else {
            return String::new();
        };
        let mut out = String::new();
        for id in std::mem::take(&mut self.asked) {
            out.push_str(&format!("\n\ndata: {}\n\n", lost.answer(&id)));
        }
        out
    }

    /// Whether a request of the engine waits for this answer.
    pub(super) fn is_awaited(&self) -> bool {
        !self.asked.is_empty()
    }

    /// The server's side broke off. The call may go on there, so its open requests stay, as after finish. Returns the
    /// last events for the engine, or nothing when it gets the broken stream.
    pub(super) fn broken(&mut self) -> String {
        self.answers.clear();
        self.unanswered()
    }

    /// A whole JSON answer. None when it is not JSON.
    pub(super) fn body(mut self, text: String) -> Option<String> {
        let text = match text.strip_prefix('\u{feff}') {
            Some(rest) => rest.to_owned(),
            None => text,
        };
        let out = match self.messages(&text) {
            Outcome::Same => Some(text),
            Outcome::Changed(text) => Some(text),
            Outcome::Gone => Some(String::new()),
            Outcome::Unreadable => None,
        };
        self.answers.clear();
        out
    }

    /// What the engine gets of one whole event.
    pub(super) fn event(&mut self, event: String) -> String {
        self.resumable |= field_values(&event, "id").any(|id| !id.is_empty());
        let odd = event.contains(ODD_LINE_ENDS);
        let Some(data) = event_data(&event) else {
            return if odd { String::new() } else { event };
        };
        // The other fields of the event, and above all its id, where a resumed stream continues.
        let keep = |data: Option<&str>| {
            let mut out = String::new();
            for field in ["id", "event", "retry"] {
                if data.is_none() && field == "event" {
                    continue;
                }
                let value = field_values(&event, field).last();
                if let Some(value) = value.filter(|v| !v.contains(ODD_LINE_ENDS)) {
                    out.push_str(&format!("{field}: {value}\n"));
                }
            }
            if let Some(data) = data {
                out.push_str(&format!("data: {}\n", escape_line_ends(data)));
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out
        };
        match self.messages(&data) {
            // Its lines are one JSON text, so they can stand on one line.
            Outcome::Same if odd => keep(Some(&data.replace('\n', " "))),
            Outcome::Same => event,
            Outcome::Changed(text) => keep(Some(&text)),
            Outcome::Gone => keep(None),
            Outcome::Unreadable => {
                self.lost = true;
                keep(None)
            }
        }
    }

    fn messages(&mut self, text: &str) -> Outcome {
        // An event that only names a place to resume from, or an empty body.
        if text.trim().is_empty() {
            return Outcome::Same;
        }
        let repaired = repair_surrogates(text);
        let stripped = strip_blocked_tools_from_body(&repaired, &self.blocked);
        let mut changed = stripped != text;
        match serde_json::from_str::<Value>(&stripped) {
            Ok(Value::Array(items)) => {
                let before = items.len();
                let kept: Vec<Value> = items
                    .into_iter()
                    .filter_map(|mut item| {
                        let keep = self.message(&mut item, &mut changed);
                        keep.then_some(item)
                    })
                    .collect();
                if kept.is_empty() && before > 0 {
                    Outcome::Gone
                } else if changed || kept.len() != before {
                    Outcome::Changed(Value::Array(kept).to_string())
                } else {
                    Outcome::Same
                }
            }
            Ok(mut message) => {
                if !self.message(&mut message, &mut changed) {
                    Outcome::Gone
                } else if changed {
                    Outcome::Changed(message.to_string())
                } else {
                    Outcome::Same
                }
            }
            Err(_) => Outcome::Unreadable,
        }
    }

    /// Whether the engine gets this message.
    fn message(&mut self, message: &mut Value, changed: &mut bool) -> bool {
        let Some(fields) = message.as_object() else {
            return true;
        };
        // A reader that ignores the case of keys would see a request here.
        if fields
            .keys()
            .any(|k| k != "method" && k.eq_ignore_ascii_case("method"))
        {
            return false;
        }
        let id = fields.get("id").filter(|id| !id.is_null());
        match (fields.get("method"), id) {
            (Some(Value::String(method)), Some(id)) => {
                let request = EngineRequest::read(fields)
                    .filter(|r| *r != EngineRequest::Roots || !self.call.registered);
                if request.is_some_and(|r| self.call.session().hand_on(id, r)) {
                    // Written again, so a key given twice is in it once.
                    *changed = true;
                    return true;
                }
                let params = fields.get("params").cloned().unwrap_or(Value::Null);
                let task = server_requests::answer(&self.call, method, id.clone(), params);
                self.answers.extend(task);
                false
            }
            (Some(Value::String(method)), None) => {
                let taken_back = method == "notifications/cancelled"
                    && message
                        .pointer("/params/requestId")
                        .is_some_and(|id| self.call.session().cancel(id));
                let keep = !taken_back && !server_requests::is_prompt(method);
                if method == "notifications/tools/list_changed" {
                    self.call.broker().forget_tools(self.call.list_of());
                }
                *changed = true;
                keep
            }
            (Some(_), _) => false,
            (None, id) => {
                if let Some(id) = id {
                    self.asked.retain(|asked| asked != id);
                }
                if let Some(error) = fields.get("error") {
                    if id.is_none() {
                        // The server refused the request as a whole and says so itself.
                        self.lost_call = None;
                    }
                    self.note_sign_in(error);
                }
                if let Some(first_page) = self.lists_tools
                    && let Some(page) = message.get_mut("result")
                {
                    let list_of = self.call.list_of();
                    *changed |= self.call.broker().ingest_tools(list_of, page, first_page);
                }
                if let Some(first_page) = self.short_list
                    && let Some(result) = message.get_mut("result")
                {
                    match tool_catalog::shorten_page(result, first_page) {
                        Shortened::Yes => *changed = true,
                        Shortened::NameTaken => self.call.session().take_describe_name(),
                        Shortened::No => {}
                    }
                }
                true
            }
        }
    }

    fn note_sign_in(&self, error: &Value) {
        let uses_sign_in = self.call.grant.configured.is_none() && !self.call.needs_no_sign_in;
        if uses_sign_in && server_requests::says_sign_in_failed(error) {
            self.call.broker().sign_in_needed(SignInNeed {
                thread_id: self.call.thread_id().to_owned(),
                server: self.call.server().to_owned(),
                account_id: self.call.account_id.clone(),
                missing_scope: false,
            });
        }
    }
}

impl Drop for MessageFilter {
    /// The engine went away before the server ended the stream: the call these requests belong to is gone.
    fn drop(&mut self) {
        for answer in &self.answers {
            answer.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_half_surrogate_pairs_are_replaced() {
        for (text, repaired) in [
            (r#""plain \\ \n \u00e9""#, None),
            (r#""\ud83d\ude00""#, None),
            (r#""\\ud83d""#, None),
            (r#""cut \ud83d""#, Some(r#""cut \ufffd""#)),
            (r#""\ude00\ud83d\ude00""#, Some(r#""\ufffd\ud83d\ude00""#)),
            (r#""\ud83d\ud83d\ude00é""#, Some(r#""\ufffd\ud83d\ude00é""#)),
            (r#""\\\uD83D""#, Some(r#""\\\ufffd""#)),
        ] {
            assert_eq!(repair_surrogates(text), repaired.unwrap_or(text));
            assert!(serde_json::from_str::<Value>(&repair_surrogates(text)).is_ok());
        }
        // Text that ends inside an escape stays as it is.
        assert_eq!(repair_surrogates(r#""\ud8"#), r#""\ud8"#);
        assert_eq!(repair_surrogates("\\"), "\\");
    }

    fn events(chunks: &[&str]) -> Vec<String> {
        let mut reader = EventReader::default();
        let mut out = Vec::new();
        for chunk in chunks {
            reader.push(chunk);
            out.extend(std::iter::from_fn(|| reader.next_event()));
        }
        let rest = reader.rest();
        out.extend((!rest.is_empty()).then_some(rest));
        out
    }

    #[test]
    fn every_line_end_of_the_format_ends_an_event() {
        for end in ["\n", "\r\n", "\r"] {
            let text = format!("id: 1{end}data: a{end}{end}: note{end}{end}data: b{end}{end}");
            let whole = events(&[&text]);
            assert_eq!(whole.len(), 3, "{end:?} {whole:?}");
            assert_eq!(whole.concat(), text);
            assert_eq!(event_data(&whole[0]).as_deref(), Some("a"));
            assert_eq!(event_data(&whole[1]), None);
            // The same events, however the text is cut.
            for cut in 1..text.len() {
                assert_eq!(
                    events(&[&text[..cut], &text[cut..]]),
                    whole,
                    "{end:?} at {cut}"
                );
            }
        }
        assert_eq!(
            events(&["data: a\n\r\ndata: b\r\n\n"]).len(),
            2,
            "mixed line ends"
        );
    }

    #[test]
    fn data_lines_join_and_a_line_without_colon_is_an_empty_value() {
        assert_eq!(
            event_data("data: a\r\ndata:b\r\n\r\n").as_deref(),
            Some("a\nb")
        );
        assert_eq!(event_data("data\n\n").as_deref(), Some(""));
        assert_eq!(event_data("database: a\n\n"), None);
        assert_eq!(event_data("\u{feff}data: a\n\n").as_deref(), Some("a"));
    }
}

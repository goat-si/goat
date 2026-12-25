//! Reads the messages in a server's answer before the engine does: takes out the requests the host answers, tools set to
//! Blocked and the long form of a large tool list, and notices an answer that says the sign-in is no longer good.

use goat2_acp_mcp_bridge::tool_catalog::{self, Shortened};
use goat2_host_ports::connectors::scope::strip_blocked_tools_from_body;
use serde_json::Value;
use tokio::task::AbortHandle;

use super::host_call::HostCall;
use super::server_requests::{self, EngineRequest, SignInNeed};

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

/// What becomes of a text of messages.
#[derive(Debug, PartialEq)]
enum Outcome {
    Same,
    Changed(String),
    /// Nothing in it is for the engine.
    Gone,
    /// Not JSON as GOAT reads it. Some clients read more (a lone surrogate, 1e999), so it never goes on.
    Unreadable,
}

/// The messages of one answer of the server, on their way to the engine.
pub(super) struct MessageFilter {
    call: HostCall,
    events: EventReader,
    /// Tools set to Blocked, when the answer is to a tools/list request.
    blocked: Vec<String>,
    /// The answer is to a tools/list request whose list may be shortened: whether it asked for the first page.
    short_list: Option<bool>,
    /// The host's answers that end with this stream when the engine goes away.
    answers: Vec<AbortHandle>,
}

impl MessageFilter {
    pub(super) fn new(call: HostCall, blocked: Vec<String>, short_list: Option<bool>) -> Self {
        Self {
            call,
            events: EventReader::default(),
            blocked,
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
        let out = if rest.is_empty() {
            rest
        } else {
            self.event(rest)
        };
        self.answers.clear();
        out
    }

    /// The server's side broke off. The call may go on there, so its open requests stay, as after finish.
    pub(super) fn detach(&mut self) {
        self.answers.clear();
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

    fn event(&mut self, event: String) -> String {
        let Some(data) = event_data(&event) else {
            return event;
        };
        // The other fields of the event, and above all its id, where a resumed stream continues.
        let keep = |data: Option<&str>| {
            let mut out = String::new();
            for field in ["id", "event", "retry"] {
                if data.is_none() && field == "event" {
                    continue;
                }
                if let Some(value) = field_values(&event, field).last() {
                    out.push_str(&format!("{field}: {value}\n"));
                }
            }
            if let Some(data) = data {
                out.push_str(&format!("data: {data}\n"));
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out
        };
        match self.messages(&data) {
            Outcome::Same => event,
            Outcome::Changed(text) => keep(Some(&text)),
            Outcome::Gone | Outcome::Unreadable => keep(None),
        }
    }

    fn messages(&mut self, text: &str) -> Outcome {
        // An event that only names a place to resume from, or an empty body.
        if text.trim().is_empty() {
            return Outcome::Same;
        }
        let stripped = strip_blocked_tools_from_body(text, &self.blocked);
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
                *changed = true;
                keep
            }
            (Some(_), _) => false,
            (None, _) => {
                if let Some(error) = fields.get("error") {
                    self.note_sign_in(error);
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

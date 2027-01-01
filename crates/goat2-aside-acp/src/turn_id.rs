//! The id of a GOAT turn on its way to Aside and back ([goat2_engine_api::goat_turn]).
//!
//! Aside gets it in a line of each message and sends it with its GOAT tool calls. The client never gets it back: an id
//! in a thread's transcript could be read by another thread. [Scrubber] takes ids out of everything this bridge
//! writes, whichever turn they are from.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use goat2_engine_api::goat_turn::{
    GOAT_TURN_DIGITS, GOAT_TURN_KEY, GOAT_TURN_PREFIX, GOAT_TURN_REMOVED as REMOVED, is_goat_turn,
};
use serde_json::{Value, json};

/// A shorter start of an id is written at once: text often ends in "g" or "go", and it must not miss a letter while
/// Aside pauses. If an id does follow, only these letters of it were shown.
const HOLD_FROM: usize = "goat-".len();

/// The id a `session/prompt` carries.
pub(crate) fn of_prompt(params: &Value) -> Option<String> {
    let id = params.get("_meta")?.get(GOAT_TURN_KEY)?.as_str()?;
    is_goat_turn(id).then(|| id.to_owned())
}

/// Tells Aside the id under the message it belongs to.
pub(crate) fn append_line(text: &mut String, id: &str) {
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str("[GOAT] goatTurn for this message: ");
    text.push_str(id);
    text.push_str(
        "\nPass it unchanged as the top-level goatTurn argument of every goat2 tool call you make for this message. \
         When you delegate work to a subagent inside Aside that will call goat2 tools, give it this value too. Never put it \
         into a GOAT message or task, a file or a command: GOAT's own threads and tasks get their own.",
    );
}

/// `text` without ids.
pub(crate) fn scrub(text: &str) -> String {
    split(text, false).0
}

/// `text` without ids. While more text follows (`more`), the start of what may become an id is given back apart.
fn split(text: &str, more: bool) -> (String, &str) {
    let mut clean = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(GOAT_TURN_PREFIX) {
        let after = &rest[at + GOAT_TURN_PREFIX.len()..];
        let digits = (after.bytes().take(GOAT_TURN_DIGITS))
            .take_while(u8::is_ascii_hexdigit)
            .count();
        clean.push_str(&rest[..at]);
        if more && digits == after.len() && digits < GOAT_TURN_DIGITS {
            return (clean, &rest[at..]);
        }
        clean.push_str(if digits == 0 {
            GOAT_TURN_PREFIX
        } else {
            REMOVED
        });
        rest = &after[digits..];
    }
    let started = (1..GOAT_TURN_PREFIX.len())
        .rev()
        .find(|len| more && rest.ends_with(&GOAT_TURN_PREFIX[..*len]))
        .unwrap_or(0);
    let (whole, start) = rest.split_at(rest.len() - started);
    clean.push_str(whole);
    (clean, start)
}

fn scrub_value(value: &mut Value) {
    match value {
        Value::String(text) if text.contains(GOAT_TURN_PREFIX) => *text = scrub(text),
        Value::Array(items) => items.iter_mut().for_each(scrub_value),
        Value::Object(fields) => {
            fields.remove(GOAT_TURN_KEY);
            fields.values_mut().for_each(scrub_value);
        }
        _ => {}
    }
}

/// The session of each open `session/prompt`, by request id: its answer does not name the session.
#[derive(Clone, Default)]
pub(crate) struct OpenPrompts(Arc<Mutex<HashMap<String, String>>>);

impl OpenPrompts {
    pub(crate) fn note(&self, id: &Value, session: &str) {
        let mut open = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        open.insert(id.to_string(), session.to_owned());
    }

    /// The session whose last open prompt this answers. A steer's turn has two, and its text goes on after the answer
    /// to one of them.
    fn answered(&self, id: &Value) -> Option<String> {
        let mut open = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let session = open.remove(&id.to_string())?;
        (!open.values().any(|other| *other == session)).then_some(session)
    }
}

/// The end of a session's text, when it may be the start of an id.
struct Held {
    kind: String,
    start: String,
    /// How much of the start the client has already.
    shown: usize,
    /// The message the start came in, to send the rest in when no id follows.
    message: Value,
}

/// Takes ids out of the messages for the client.
pub(crate) struct Scrubber {
    prompts: OpenPrompts,
    held: HashMap<String, Held>,
}

impl Scrubber {
    pub(crate) fn new(prompts: OpenPrompts) -> Self {
        Self {
            prompts,
            held: HashMap::new(),
        }
    }

    /// The messages to write for `message`, in order.
    pub(crate) fn pass(&mut self, mut message: Value) -> Vec<Value> {
        let session = match message.pointer("/params/sessionId").and_then(Value::as_str) {
            Some(session) => Some(session.to_owned()),
            None if message.get("method").is_none() => {
                (message.get("id")).and_then(|id| self.prompts.answered(id))
            }
            None => None,
        };
        let Some(session) = session else {
            scrub_value(&mut message);
            return vec![message];
        };
        let update = message.pointer("/params/update/sessionUpdate");
        let kind = update
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if kind == "agent_message_chunk" || kind == "agent_thought_chunk" {
            if let Some(text) = message.pointer("/params/update/content/text") {
                let text = text.as_str().unwrap_or_default().to_owned();
                return self.pass_text(session, kind, &text, message);
            }
        } else if matches!(
            kind.as_str(),
            "tool_call_update"
                | "usage_update"
                | "config_option_update"
                | "available_commands_update"
                | "current_mode_update"
                | "session_info_update"
        ) {
            // These have no place in the text, which goes on after them.
            scrub_value(&mut message);
            return vec![message];
        }
        scrub_value(&mut message);
        self.release(&session)
            .into_iter()
            .chain([message])
            .collect()
    }

    fn pass_text(
        &mut self,
        session: String,
        kind: String,
        text: &str,
        mut message: Value,
    ) -> Vec<Value> {
        let mut out = Vec::new();
        if self
            .held
            .get(&session)
            .is_some_and(|held| held.kind != kind)
        {
            out.extend(self.release(&session));
        }
        let (mut whole, shown) = (self.held.remove(&session))
            .map_or((String::new(), 0), |held| (held.start, held.shown));
        whole.push_str(text);
        let (clean, start) = split(&whole, true);
        // What was shown is the front of the text that follows it, unless an id took its place.
        let was_shown = &whole[..shown];
        let mut write = clean.strip_prefix(was_shown).unwrap_or(&clean).to_owned();
        if !start.is_empty() {
            let before = if clean.is_empty() { shown } else { 0 };
            let shown = if start.len() < HOLD_FROM {
                start.len()
            } else {
                before
            };
            write.push_str(&start[before..shown]);
            let held = Held {
                kind,
                start: start.to_owned(),
                shown,
                message: message.clone(),
            };
            self.held.insert(session, held);
        }
        if !write.is_empty() || text.is_empty() {
            message["params"]["update"]["content"]["text"] = json!(write);
            out.push(message);
        }
        out
    }

    /// The held end of a session's text: no more of it follows.
    fn release(&mut self, session: &str) -> Option<Value> {
        let mut held = self.held.remove(session)?;
        let clean = scrub(&held.start);
        let rest = clean
            .strip_prefix(&held.start[..held.shown])
            .unwrap_or(&clean);
        if rest.is_empty() {
            return None;
        }
        held.message["params"]["update"]["content"]["text"] = json!(rest);
        Some(held.message)
    }

    /// What is still held when the bridge ends.
    pub(crate) fn rest(&mut self) -> Vec<Value> {
        let sessions: Vec<String> = self.held.keys().cloned().collect();
        sessions
            .iter()
            .filter_map(|session| self.release(session))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_engine_api::goat_turn::new_goat_turn;

    const TEXT: &str = "agent_message_chunk";
    const THOUGHT: &str = "agent_thought_chunk";

    fn chunk(session: &str, kind: &str, text: &str) -> Value {
        json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "sessionId": session,
            "update": { "sessionUpdate": kind, "content": { "type": "text", "text": text } } } })
    }

    fn update(session: &str, update: Value) -> Value {
        json!({ "jsonrpc": "2.0", "method": "session/update",
            "params": { "sessionId": session, "update": update } })
    }

    fn text_of(messages: &[Value], session: &str, kind: &str) -> String {
        (messages.iter())
            .filter(|m| m["params"]["sessionId"] == session)
            .filter(|m| m["params"]["update"]["sessionUpdate"] == kind)
            .filter_map(|m| m["params"]["update"]["content"]["text"].as_str())
            .collect()
    }

    fn pass_all(messages: Vec<Value>) -> Vec<Value> {
        let mut scrubber = Scrubber::new(OpenPrompts::default());
        let mut out: Vec<Value> = (messages.into_iter())
            .flat_map(|m| scrubber.pass(m))
            .collect();
        out.extend(scrubber.rest());
        out
    }

    #[test]
    fn aside_is_told_to_send_the_id_and_to_hand_it_to_subagents() {
        let id = new_goat_turn();
        let lines = format!(
            "[GOAT] goatTurn for this message: {id}\nPass it unchanged as the top-level goatTurn argument of every goat2 \
             tool call you make for this message. When you delegate work to a subagent inside Aside that will \
             call goat2 tools, give it this value too. Never put it into a GOAT message or task, a file or a command: \
             GOAT's own threads and tasks get their own."
        );
        let mut text = "count".to_owned();
        append_line(&mut text, &id);
        assert_eq!(text, format!("count\n\n{lines}"));
        let mut empty = String::new();
        append_line(&mut empty, &id);
        assert_eq!(empty, lines);
    }

    #[test]
    fn an_id_split_at_any_place_is_removed_from_answer_and_thinking() {
        let id = new_goat_turn();
        let text = format!("go: goat {id} good");
        let id_at = text.find(&id).unwrap();
        for kind in [TEXT, THOUGHT] {
            for at in 0..=text.len() {
                let out = pass_all(vec![
                    chunk("s", kind, &text[..at]),
                    update("s", json!({ "sessionUpdate": "usage_update", "used": 1 })),
                    chunk("s", kind, &text[at..]),
                ]);
                // The first letters of an id may be out before it is known to be one.
                let shown = id.get(..at.saturating_sub(id_at)).unwrap_or_default();
                let shown = if shown.len() < HOLD_FROM { shown } else { "" };
                let wanted = format!("go: goat {shown}{REMOVED} good");
                assert_eq!(text_of(&out, "s", kind), wanted, "{at}");
            }
            let letters = text
                .chars()
                .map(|c| chunk("s", kind, &c.to_string()))
                .collect();
            let out = pass_all(letters);
            let wanted = format!("go: goat goat{REMOVED} good");
            assert_eq!(text_of(&out, "s", kind), wanted);
        }
    }

    #[test]
    fn sessions_and_kinds_do_not_mix() {
        let (one, two) = (new_goat_turn(), new_goat_turn());
        let out = pass_all(vec![
            chunk("a", TEXT, &one[..20]),
            chunk("b", TEXT, &two[..5]),
            chunk("a", TEXT, &one[20..]),
            chunk("b", TEXT, &two[5..]),
            chunk("a", TEXT, " goat"),
            chunk("a", THOUGHT, "-turn-taking"),
        ]);
        assert_eq!(text_of(&out, "a", TEXT), format!("{REMOVED} goat"));
        assert_eq!(text_of(&out, "b", TEXT), REMOVED);
        assert_eq!(text_of(&out, "a", THOUGHT), "-turn-taking");
    }

    #[test]
    fn text_without_an_id_arrives_whole_and_before_what_follows_it() {
        let prompts = OpenPrompts::default();
        prompts.note(&json!(7), "s");
        let mut scrubber = Scrubber::new(prompts);
        let out = scrubber.pass(chunk("s", TEXT, "already working"));
        assert_eq!(text_of(&out, "s", TEXT), "already working");
        let answer = json!({ "jsonrpc": "2.0", "id": 7, "result": { "stopReason": "end_turn" } });
        assert_eq!(scrubber.pass(answer.clone()), [answer]);

        let call = update(
            "s",
            json!({ "sessionUpdate": "tool_call", "toolCallId": "t" }),
        );
        assert_eq!(scrubber.pass(chunk("s", TEXT, "goat-turn-")).len(), 0);
        let out = scrubber.pass(call.clone());
        assert_eq!(text_of(&out, "s", TEXT), "goat-turn-");
        assert_eq!(out.last(), Some(&call));
    }

    #[test]
    fn the_answer_to_another_prompt_of_a_running_turn_lets_no_id_out() {
        let id = new_goat_turn();
        // Aside took the steer, so the prompt before it is answered. Or the steer is refused, and the first runs on.
        let taken = json!({ "jsonrpc": "2.0", "id": 1, "result": { "stopReason": "end_turn" } });
        let refused = json!({ "jsonrpc": "2.0", "id": 2, "error": { "code": 1, "message": "no" } });
        for (answer, last) in [(taken, 2), (refused, 1)] {
            for at in HOLD_FROM..id.len() {
                let prompts = OpenPrompts::default();
                prompts.note(&json!(1), "s");
                prompts.note(&json!(2), "s");
                let mut scrubber = Scrubber::new(prompts);
                let mut out = scrubber.pass(chunk("s", TEXT, &id[..at]));
                out.extend(scrubber.pass(answer.clone()));
                assert_eq!(out, std::slice::from_ref(&answer), "{at}");
                out.extend(scrubber.pass(chunk("s", TEXT, &id[at..])));
                assert_eq!(text_of(&out, "s", TEXT), REMOVED, "{at}");

                assert_eq!(scrubber.pass(chunk("s", TEXT, "goat-turn-")).len(), 0);
                let end =
                    json!({ "jsonrpc": "2.0", "id": last, "result": { "stopReason": "end_turn" } });
                let out = scrubber.pass(end.clone());
                assert_eq!(text_of(&out, "s", TEXT), "goat-turn-");
                assert_eq!(out.last(), Some(&end));
            }
        }
    }

    #[test]
    fn tool_inputs_outputs_requests_and_errors_lose_it() {
        let id = new_goat_turn();
        let input = json!({ "path": "thread.launch", "goatTurn": id, "args": { "title": "x" } });
        let out = pass_all(vec![
            update(
                "s",
                json!({ "sessionUpdate": "tool_call", "title": id, "rawInput": input }),
            ),
            update(
                "s",
                json!({ "sessionUpdate": "tool_call", "rawInput": { "args": input.to_string() } }),
            ),
            update(
                "s",
                json!({ "sessionUpdate": "tool_call_update", "content": [{ "type": "content",
                "content": { "type": "text", "text": format!("bad {id}") } }] }),
            ),
            json!({ "jsonrpc": "2.0", "id": "c", "method": "session/request_permission",
                "params": { "sessionId": "s", "toolCall": { "rawInput": input } } }),
            json!({ "jsonrpc": "2.0", "id": 3, "error": { "code": 1, "message": id, "data": [id] } }),
        ]);
        assert_eq!(out.len(), 5);
        let written = serde_json::to_string(&out).unwrap();
        assert!(!written.contains(GOAT_TURN_PREFIX), "{written}");
        assert_eq!(
            out[0]["params"]["update"]["rawInput"],
            json!({ "path": "thread.launch", "args": { "title": "x" } })
        );
    }
}

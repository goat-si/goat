//! The tool calls of a Remote Control turn, reported with their input.
//!
//! Aside drafts a call while its input is still being written. The client draws a running tool once, from
//! the first report, so a call is held until its input is whole: when something else follows, when the
//! message that has it is finished, or when nothing changed for a while.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::cli::tool_kind_for_name;

/// An input that did not change for this long counts as whole.
const WHOLE_AFTER: Duration = Duration::from_millis(500);

/// The fields that may hold the input of a call. The first is the one of the message format Aside's
/// messages look like. No live frame confirmed it, so the usual other names count too.
const INPUT_KEYS: [&str; 4] = ["arguments", "args", "input", "rawInput"];

pub(crate) struct ToolCalls {
    updates: mpsc::UnboundedSender<Value>,
    /// In the order they came.
    calls: Vec<Call>,
}

#[derive(Default)]
struct Call {
    id: String,
    name: String,
    input: Option<Value>,
    /// The name and input the client has.
    reported: Option<(String, Option<Value>)>,
    /// When a held change counts as whole.
    due: Option<Instant>,
    /// An approval was open during the call. Its request replaced the name and input the client had.
    asked: bool,
    finished: bool,
}

impl ToolCalls {
    pub(crate) fn new(updates: mpsc::UnboundedSender<Value>) -> Self {
        Self {
            updates,
            calls: Vec::new(),
        }
    }

    /// Takes the newest draft of a call.
    pub(crate) fn draft(&mut self, value: &Value) {
        let Some(id) = value.get("id").and_then(Value::as_str) else {
            return;
        };
        for other in self.calls.iter_mut().filter(|call| call.id != id) {
            other.report(&self.updates);
        }
        let Some(call) = open_call(&mut self.calls, id) else {
            return;
        };
        call.take(value);
        if call.asked {
            // The client checks the answer against the newest input, so it has to know this one now.
            call.report(&self.updates);
        } else {
            call.due = call.is_changed().then(|| Instant::now() + WHOLE_AFTER);
        }
    }

    /// Reports the calls of a finished assistant message, also those no draft named.
    pub(crate) fn committed(&mut self, message: &Value) {
        let blocks = message.get("content").and_then(Value::as_array);
        for block in blocks.into_iter().flatten() {
            if block.get("type").and_then(Value::as_str) == Some("toolCall")
                && let Some(id) = block.get("id").and_then(Value::as_str)
                && let Some(call) = open_call(&mut self.calls, id)
            {
                call.take(block);
                call.report(&self.updates);
            }
        }
    }

    /// Reports what is still held.
    pub(crate) fn report_held(&mut self) {
        for call in &mut self.calls {
            call.report(&self.updates);
        }
    }

    /// Returns when some held input counts as whole. Never without one.
    pub(crate) async fn overdue(&self) {
        match self.calls.iter().filter_map(|call| call.due).min() {
            Some(at) => tokio::time::sleep_until(at).await,
            None => std::future::pending().await,
        }
    }

    pub(crate) fn report_overdue(&mut self) {
        let now = Instant::now();
        for call in &mut self.calls {
            if call.due.is_some_and(|at| at <= now) {
                call.report(&self.updates);
            }
        }
    }

    /// Reports a call that is about to have output.
    pub(crate) fn started(&mut self, id: &str) {
        if let Some(call) = self.calls.iter_mut().find(|call| call.id == id) {
            call.report(&self.updates);
        }
    }

    /// Aside waits for an answer, which the client asks for next.
    pub(crate) fn suspended(&mut self) {
        self.report_held();
        for call in self.calls.iter_mut().filter(|call| !call.finished) {
            call.asked = true;
        }
    }

    /// The result of a call is there. Whatever comes for it after that is late.
    pub(crate) fn finished(&mut self, id: &str) {
        let Some(call) = self.calls.iter_mut().find(|call| call.id == id) else {
            return;
        };
        if call.asked && !call.finished {
            call.send(&self.updates);
        } else {
            call.report(&self.updates);
        }
        call.finished = true;
    }
}

/// The call with this id, new or known. None once it is finished.
fn open_call<'a>(calls: &'a mut Vec<Call>, id: &str) -> Option<&'a mut Call> {
    let at = calls
        .iter()
        .position(|call| call.id == id)
        .unwrap_or_else(|| {
            calls.push(Call {
                id: id.to_owned(),
                name: "tool".to_owned(),
                ..Call::default()
            });
            calls.len() - 1
        });
    Some(&mut calls[at]).filter(|call| !call.finished)
}

impl Call {
    /// A name or input that is missing is not there yet, so an earlier one stays.
    fn take(&mut self, value: &Value) {
        let name = value.get("name").and_then(Value::as_str);
        if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
            self.name = name.to_owned();
        }
        if let Some(input) = raw_input(value) {
            self.input = Some(input);
        }
    }

    fn is_changed(&self) -> bool {
        let reported = self.reported.as_ref();
        reported.is_none_or(|(name, input)| *name != self.name || *input != self.input)
    }

    fn report(&mut self, updates: &mpsc::UnboundedSender<Value>) {
        if !self.finished && self.is_changed() {
            self.send(updates);
        }
    }

    fn send(&mut self, updates: &mpsc::UnboundedSender<Value>) {
        let mut update = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": self.id,
            "title": self.name,
            "kind": tool_kind_for_name(&self.name)
        });
        if self.reported.is_none() {
            update["sessionUpdate"] = json!("tool_call");
            update["status"] = json!("in_progress");
        }
        if let Some(input) = &self.input {
            update["rawInput"] = input.clone();
        }
        let _ = updates.send(update);
        self.reported = Some((self.name.clone(), self.input.clone()));
        self.due = None;
    }
}

/// The input of a call as ACP has it. None when there is none yet, or only the start of its JSON.
fn raw_input(value: &Value) -> Option<Value> {
    let mut fields = INPUT_KEYS.iter().filter_map(|key| value.get(key));
    let input = fields.find(|input| !input.is_null())?;
    let text = match input {
        Value::Object(_) | Value::Array(_) => return Some(input.clone()),
        Value::String(text) => text.trim(),
        _ => return None,
    };
    if text.starts_with(['{', '[']) {
        return serde_json::from_str(text).ok();
    }
    (!text.is_empty()).then(|| json!({ "args": text }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_input_of_a_call_is_read_under_each_name_and_form() {
        let ls = json!({ "command": "ls" });
        for key in INPUT_KEYS {
            assert_eq!(raw_input(&json!({ key: ls })), Some(ls.clone()), "{key}");
        }
        let read = |input: Value| raw_input(&json!({ "arguments": input }));
        assert_eq!(read(json!(" {\"command\":\"ls\"} ")), Some(ls));
        assert_eq!(read(json!([1, 2])), Some(json!([1, 2])));
        assert_eq!(read(json!("ls -la")), Some(json!({ "args": "ls -la" })));
        for none in [
            json!("{\"comm"),
            json!("[1,"),
            json!("  "),
            json!(7),
            json!(true),
        ] {
            assert_eq!(read(none.clone()), None, "{none}");
        }
        let second = json!({ "arguments": null, "input": { "a": 1 } });
        assert_eq!(raw_input(&second), Some(json!({ "a": 1 })));
        assert_eq!(raw_input(&json!({ "id": "t1" })), None);
    }

    #[test]
    fn nothing_is_reported_for_a_call_after_its_result() {
        let (updates, mut sent) = mpsc::unbounded_channel();
        let mut calls = ToolCalls::new(updates);
        let call = |input: &str| json!({ "type": "toolCall", "id": "t1", "name": "bash", "arguments": { "command": input } });
        calls.draft(&call("ls"));
        assert!(sent.try_recv().is_err(), "held");
        calls.finished("t1");
        assert_eq!(sent.try_recv().expect("call")["sessionUpdate"], "tool_call");
        calls.draft(&call("late"));
        calls.committed(&json!({ "content": [call("late")] }));
        calls.suspended();
        calls.finished("t1");
        assert!(sent.try_recv().is_err());
    }
}

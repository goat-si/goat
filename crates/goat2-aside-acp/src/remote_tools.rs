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
    /// The input came with a finished message.
    whole: bool,
    /// The approval opened before the input was known to be whole. The client would show it as the whole
    /// command, so it has none until the call goes on.
    withheld: bool,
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
                call.whole = true;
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
            call.withheld = false;
            call.report(&self.updates);
        }
    }

    /// Aside waits for an answer, which the client asks for next.
    pub(crate) fn suspended(&mut self) {
        let open = |call: &&mut Call| !call.finished && !call.asked;
        for call in self.calls.iter_mut().filter(open) {
            call.asked = true;
            if call.whole {
                call.report(&self.updates);
            } else {
                call.withheld = true;
                call.send(&self.updates);
            }
        }
    }

    /// The result of a call is there. Whatever comes for it after that is late.
    pub(crate) fn finished(&mut self, id: &str) {
        let Some(call) = self.calls.iter_mut().find(|call| call.id == id) else {
            return;
        };
        call.withheld = false;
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
        self.due = None;
        if !self.finished && !self.withheld && self.is_changed() {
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
        let input = self.input.clone().filter(|_| !self.withheld);
        match (&input, &self.reported) {
            (Some(input), _) => update["rawInput"] = input.clone(),
            // Takes back what the client has.
            (None, Some((_, Some(_)))) => update["rawInput"] = Value::Null,
            _ => {}
        }
        let _ = updates.send(update);
        self.reported = Some((self.name.clone(), input));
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

    fn call(command: &str) -> Value {
        json!({ "type": "toolCall", "id": "t1", "name": "bash", "arguments": { "command": command } })
    }

    fn message(command: &str) -> Value {
        json!({ "content": [call(command)] })
    }

    /// The kind and command of each update sent so far.
    fn sent(updates: &mut mpsc::UnboundedReceiver<Value>) -> Vec<(String, Option<String>)> {
        std::iter::from_fn(|| updates.try_recv().ok())
            .map(|update| {
                let command = update.pointer("/rawInput/command").and_then(Value::as_str);
                let kind = update["sessionUpdate"].as_str().expect("kind").to_owned();
                (kind, command.map(str::to_owned))
            })
            .collect()
    }

    fn new(command: Option<&str>) -> (String, Option<String>) {
        ("tool_call".to_owned(), command.map(str::to_owned))
    }

    fn update(command: &str) -> (String, Option<String>) {
        ("tool_call_update".to_owned(), Some(command.to_owned()))
    }

    #[tokio::test(start_paused = true)]
    async fn a_draft_is_held_until_it_did_not_change_for_a_while() {
        let (updates, mut seen) = mpsc::unbounded_channel();
        let mut calls = ToolCalls::new(updates);
        for command in ["l", "ls", "ls -la"] {
            calls.draft(&call(command));
            tokio::time::advance(WHOLE_AFTER / 2).await;
            calls.report_overdue();
            assert_eq!(sent(&mut seen), []);
        }
        calls.overdue().await;
        calls.report_overdue();
        assert_eq!(sent(&mut seen), [new(Some("ls -la"))]);
    }

    /// A deadline that stays behind would wake the turn again and again.
    #[tokio::test(start_paused = true)]
    async fn a_change_that_is_taken_back_leaves_no_deadline() {
        let (updates, mut seen) = mpsc::unbounded_channel();
        let mut calls = ToolCalls::new(updates);
        calls.committed(&message("a"));
        calls.draft(&call("b"));
        calls.committed(&message("a"));
        assert_eq!(sent(&mut seen), [new(Some("a"))]);
        let overdue = tokio::time::timeout(WHOLE_AFTER * 4, calls.overdue());
        assert!(overdue.await.is_err());
    }

    /// The client shows the input it has as the whole command when it asks.
    #[tokio::test(start_paused = true)]
    async fn an_approval_does_not_show_an_input_that_may_not_be_whole() {
        for shown_before in [false, true] {
            let (updates, mut seen) = mpsc::unbounded_channel();
            let mut calls = ToolCalls::new(updates);
            calls.draft(&call("rm -rf /tmp/a"));
            if shown_before {
                calls.overdue().await;
                calls.report_overdue();
                assert_eq!(sent(&mut seen), [new(Some("rm -rf /tmp/a"))]);
                calls.suspended();
                let update = seen.try_recv().expect("an update");
                assert_eq!(update.get("rawInput"), Some(&Value::Null));
            } else {
                calls.suspended();
                assert_eq!(sent(&mut seen), [new(None)]);
            }
            // The same question can be announced twice.
            calls.suspended();
            calls.committed(&message("rm -rf /tmp/a /tmp/b"));
            calls.report_held();
            assert_eq!(sent(&mut seen), []);
            calls.finished("t1");
            assert_eq!(sent(&mut seen), [update("rm -rf /tmp/a /tmp/b")]);
        }
    }

    #[test]
    fn a_whole_input_that_changes_during_an_approval_goes_out_at_once() {
        let (updates, mut seen) = mpsc::unbounded_channel();
        let mut calls = ToolCalls::new(updates);
        calls.committed(&message("ls"));
        calls.suspended();
        calls.draft(&call("ls -la"));
        assert_eq!(sent(&mut seen), [new(Some("ls")), update("ls -la")]);
    }

    #[test]
    fn nothing_is_reported_for_a_call_after_its_result() {
        let (updates, mut seen) = mpsc::unbounded_channel();
        let mut calls = ToolCalls::new(updates);
        calls.draft(&call("ls"));
        calls.finished("t1");
        assert_eq!(sent(&mut seen), [new(Some("ls"))]);
        calls.draft(&call("late"));
        calls.committed(&message("late"));
        calls.suspended();
        calls.finished("t1");
        assert_eq!(sent(&mut seen), []);
    }
}

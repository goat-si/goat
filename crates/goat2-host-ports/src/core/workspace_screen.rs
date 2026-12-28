//! Reduces a tool result to ids, states and numbers where it speaks about a thread whose Google
//! Workspace data the reader may not get.

use std::collections::{BTreeMap, BTreeSet};

use goat2_contracts::ThreadId;
use goat2_host_connectors::google_ai_transfer::WORKSPACE_CONNECTORS;
use serde_json::{Map, Value, json};

use super::google_ai_transfer::{TaintUnavailable, TransferRefusal, WorkspaceSet};

/// Who a tool result goes to.
#[derive(Debug, Clone, Copy)]
pub enum ResultReader<'a> {
    Thread(&'a ThreadId),
    /// Another machine. It cannot say which model reads the answer or remember what it holds.
    OtherMachine,
}

/// What screening asks the host about its threads.
pub trait WorkspaceThreads {
    /// The connectors whose data a thread holds. None for an id that names no thread of this host.
    fn held(&self, id: &ThreadId) -> Option<Result<WorkspaceSet, TaintUnavailable>>;
    /// Whether the model the thread runs now may still get what the thread holds.
    fn may_run(&self, id: &ThreadId, held: &WorkspaceSet) -> bool;
    /// Asks whether the model the thread runs now may get this data of these chats, and marks the
    /// thread if so.
    fn admit_running(
        &self,
        id: &ThreadId,
        incoming: &WorkspaceSet,
        from: &[ThreadId],
    ) -> Option<TransferRefusal>;
    /// Whether the policy may stop what this thread holds, or what comes to it.
    fn is_checked(&self, id: &ThreadId) -> bool;
}

/// Calls made to read what another thread said. Others answer with it only by the way, so they
/// leave it out and never mark the caller.
fn asks_for_content(path: &str, args: &Value) -> bool {
    match path {
        "thread.read"
        | "thread.wait"
        | "thread.replies_read"
        | "thread.replies_inbox"
        | "thread.turn_diff"
        | "thread.diff"
        | "task.read"
        | "decision.read"
        | "artifact.read"
        | "board.read"
        | "board.wait" => true,
        "task.create" | "thread.start" => args.get("mode").and_then(Value::as_str) == Some("wait"),
        "thread.send" => args.get("waitForReply").and_then(Value::as_bool) == Some(true),
        _ => false,
    }
}

/// Text under these names never carries what a chat said. Any other text is dropped, so a field
/// added later is left out until someone looks at it.
const PLAIN_TEXT_FIELDS: [&str; 40] = [
    "id",
    "threadId",
    "childThreadId",
    "parentThreadId",
    "taskId",
    "runId",
    "childRunId",
    "activeRunId",
    "inputId",
    "itemId",
    "eventId",
    "boardId",
    "memberId",
    "projectId",
    "nodeId",
    "hostId",
    "host",
    "status",
    "phase",
    "kind",
    "type",
    "state",
    "outcome",
    "view",
    "mode",
    "role",
    "epoch",
    "cursor",
    "nextCursor",
    "createdAt",
    "updatedAt",
    "startedAt",
    "completedAt",
    "lastActivityAt",
    "expiresAt",
    "providerInstanceId",
    "instanceId",
    "driver",
    "model",
    "runtimeMode",
];

/// Every text of `value` that could be an id, split by whether it sits inside a list.
fn ids_in(value: &Value, in_list: bool, found: &mut dyn FnMut(&str, bool)) {
    match value {
        Value::String(text) if text.len() <= 200 && !text.contains(char::is_whitespace) => {
            found(text, in_list);
        }
        Value::Array(items) => items.iter().for_each(|item| ids_in(item, true, found)),
        Value::Object(fields) => fields.values().for_each(|v| ids_in(v, in_list, found)),
        _ => {}
    }
}

/// `value` without lists and without text outside [PLAIN_TEXT_FIELDS].
fn reduced(value: &Value) -> Value {
    let Value::Object(fields) = value else {
        return match value {
            Value::String(_) | Value::Array(_) => Value::Null,
            plain => plain.clone(),
        };
    };
    let kept: Map<String, Value> = fields
        .iter()
        .filter(|(name, value)| match value {
            Value::String(_) => PLAIN_TEXT_FIELDS.contains(&name.as_str()),
            Value::Array(items) => items.is_empty(),
            _ => true,
        })
        .map(|(name, value)| {
            let value = match value {
                Value::Object(_) => reduced(value),
                plain => plain.clone(),
            };
            (name.clone(), value)
        })
        .collect();
    Value::Object(kept)
}

/// Reduces each list entry that names a hidden id and leaves the others as they are.
fn reduce_entries(value: &mut Value, hidden: &BTreeSet<String>) {
    match value {
        Value::Array(items) => {
            for item in items {
                let mut names_hidden = false;
                ids_in(item, true, &mut |id, _| names_hidden |= hidden.contains(id));
                if names_hidden {
                    *item = reduced(item);
                }
            }
        }
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|value| reduce_entries(value, hidden)),
        _ => {}
    }
}

/// The ids of the boards a call is about.
pub fn boards_in(args: &Value, value: &Value) -> BTreeSet<String> {
    let mut boards = BTreeSet::new();
    for source in [args, value] {
        ids_in(source, false, &mut |id, _| {
            if id.starts_with("brd_") {
                boards.insert(id.to_owned());
            }
        });
    }
    boards
}

/// `value` with the text of threads left out whose Workspace data the reader may not get. `members`
/// names the thread behind each board member id.
pub fn screen_result(
    host: &dyn WorkspaceThreads,
    reader: ResultReader<'_>,
    path: &str,
    args: &Value,
    value: Value,
    members: &BTreeMap<String, ThreadId>,
) -> Value {
    screen(host, reader, path, args, value, members, None)
}

/// [screen_result]. still_allowed: whether the reader may get more of what it holds, once known.
fn screen(
    host: &dyn WorkspaceThreads,
    reader: ResultReader<'_>,
    path: &str,
    args: &Value,
    mut value: Value,
    members: &BTreeMap<String, ThreadId>,
    mut still_allowed: Option<bool>,
) -> Value {
    let held = match reader {
        ResultReader::Thread(id) => host.held(id).and_then(Result::ok).unwrap_or_default(),
        ResultReader::OtherMachine => WorkspaceSet::new(),
    };
    let mut seen = BTreeMap::<String, bool>::new();
    // None: could not be read, so it stays hidden whatever the reader may get.
    let mut incoming = Some(WorkspaceSet::new());
    let mut hidden_threads = Vec::new();
    // What the reader gets because it has such data already, and from whom.
    let (mut passed, mut passed_threads) = (WorkspaceSet::new(), Vec::new());
    let mut is_hidden = |id: &str| {
        if let Some(known) = seen.get(id) {
            return *known;
        }
        let thread = members.get(id).cloned().unwrap_or_else(|| id.into());
        let own = matches!(reader, ResultReader::Thread(reader) if *reader == thread);
        let hidden = !own
            && match host.held(&thread) {
                None => false,
                Some(Ok(data)) if data.is_empty() => false,
                // Text of a chat in full access may leave this machine.
                Some(_)
                    if matches!(reader, ResultReader::OtherMachine)
                        && !host.is_checked(&thread) =>
                {
                    false
                }
                // The reader has such data already, but its account may no longer be allowed more.
                Some(Ok(data))
                    if data.is_subset(&held)
                        && *still_allowed.get_or_insert_with(|| match reader {
                            ResultReader::Thread(id) => host.may_run(id, &held),
                            ResultReader::OtherMachine => false,
                        }) =>
                {
                    passed.extend(data);
                    passed_threads.push(thread);
                    false
                }
                Some(Ok(data)) => {
                    if let Some(incoming) = &mut incoming {
                        incoming.extend(data);
                    }
                    hidden_threads.push(thread);
                    true
                }
                Some(Err(_)) => {
                    incoming = None;
                    hidden_threads.push(thread);
                    true
                }
            };
        seen.insert(id.to_owned(), hidden);
        hidden
    };
    let mut hidden = BTreeSet::new();
    // The whole result is about a thread named in the call or outside any list.
    let mut about_hidden = false;
    ids_in(args, false, &mut |id, in_list| {
        if is_hidden(id) {
            // Every row of a batch status names its own thread.
            if in_list && path == "thread.status" {
                hidden.insert(id.to_owned());
            } else {
                about_hidden = true;
            }
        }
    });
    ids_in(&value, false, &mut |id, in_list| {
        if is_hidden(id) {
            about_hidden |= !in_list;
            hidden.insert(id.to_owned());
        }
    });
    if let ResultReader::Thread(id) = reader
        && !passed.is_empty()
        && host.admit_running(id, &passed, &passed_threads).is_some()
    {
        // Refused since it was asked, or the arrival could not be written: nothing passes unseen.
        return screen(host, reader, path, args, value, members, Some(false));
    }
    if !about_hidden && hidden.is_empty() {
        return value;
    }
    let mut left = value.clone();
    if about_hidden {
        left = reduced(&left);
    } else {
        reduce_entries(&mut left, &hidden);
    }
    if left == value {
        return value;
    }
    if let ResultReader::Thread(id) = reader
        && !host.is_checked(id)
    {
        // It gets everything, and its mark says so. What could not be read counts as every app.
        let every = || WORKSPACE_CONNECTORS.map(str::to_owned).into();
        let all = incoming.clone().unwrap_or_else(every);
        // Refused only when the check was turned on meanwhile. Then the rules below hold.
        if host.admit_running(id, &all, &hidden_threads).is_none() {
            return value;
        }
    }
    let refusal = match (reader, incoming) {
        (ResultReader::Thread(id), Some(incoming)) if asks_for_content(path, args) => {
            match host.admit_running(id, &incoming, &hidden_threads) {
                None => return value,
                refusal => refusal,
            }
        }
        _ => None,
    };
    value = left;
    if !value.is_object() {
        value = json!({ "result": value });
    }
    value["withheld"] = match refusal {
        Some(refusal) => json!({"code": refusal.code(), "message": refusal.message()}),
        None => json!({
            "code": goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED,
            "message": match reader {
                ResultReader::Thread(_) => "Titles and text of chats that hold Google Workspace data were left out.",
                ResultReader::OtherMachine => "Google Workspace data stays on the machine it was read on.",
            },
        }),
    };
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reader that holds mail and is refused between the question and the arrival.
    struct Withdrawn(std::cell::Cell<usize>);

    impl WorkspaceThreads for Withdrawn {
        fn held(&self, _: &ThreadId) -> Option<Result<WorkspaceSet, TaintUnavailable>> {
            Some(Ok(["gmail".to_owned()].into()))
        }
        fn may_run(&self, _: &ThreadId, _: &WorkspaceSet) -> bool {
            true
        }
        fn admit_running(
            &self,
            _: &ThreadId,
            _: &WorkspaceSet,
            _: &[ThreadId],
        ) -> Option<TransferRefusal> {
            self.0.set(self.0.get() + 1);
            Some(TransferRefusal::Unavailable)
        }
        fn is_checked(&self, _: &ThreadId) -> bool {
            true
        }
    }

    #[test]
    fn a_reader_refused_at_the_last_moment_gets_no_words() {
        let host = Withdrawn(Default::default());
        let reader = ThreadId::from("thr_reader");
        let value = json!({"thread": {"id": "thr_mail", "title": "Mail from Ann"}});
        let args = json!({"threadId": "thr_mail"});
        let reader = ResultReader::Thread(&reader);
        let got = screen_result(&host, reader, "thread.read", &args, value, &BTreeMap::new());
        assert!(!got.to_string().contains("Ann"), "{got}");
        assert_eq!(
            got["withheld"]["code"],
            goat2_contracts::GOOGLE_AI_TRANSFER_UNAVAILABLE
        );
        assert_eq!(host.0.get(), 2);
    }

    #[test]
    fn a_reduced_result_keeps_ids_and_states_and_no_words() {
        let status = json!({
            "threadId": "thr_1", "status": "idle", "busy": false, "seq": 7, "lines": [],
            "title": "Mail from Ann", "link": "[Mail](goat-thread://v1/thr_1)", "newField": "x",
            "card": {"id": "thr_1", "latestAnswerExcerpt": "Dear Ann"}, "items": ["words"]
        });
        assert_eq!(
            reduced(&status),
            json!({
                "threadId": "thr_1", "status": "idle", "busy": false, "seq": 7, "lines": [],
                "card": {"id": "thr_1"}
            })
        );
        assert_eq!(reduced(&reduced(&status)), reduced(&status));
        assert_eq!(reduced(&json!("words")), Value::Null);
    }

    #[test]
    fn only_entries_that_name_a_hidden_thread_are_reduced() {
        let mut list = json!({"threads": [
            {"id": "thr_1", "title": "Mail"},
            {"id": "thr_2", "title": "Code"},
            {"thread": {"id": "thr_1"}, "snippet": "Dear Ann"}
        ], "hasMore": false});
        reduce_entries(&mut list, &BTreeSet::from(["thr_1".to_owned()]));
        assert_eq!(
            list,
            json!({"threads": [
                {"id": "thr_1"},
                {"id": "thr_2", "title": "Code"},
                {"thread": {"id": "thr_1"}}
            ], "hasMore": false})
        );
    }
}

//! Google Workspace data on its way from one thread to another reader: messages, child results,
//! tool results and other machines. The reader is checked first, then marked, then gets the content.
//! A refused reader gets nothing and is not marked.

use std::collections::{BTreeMap, BTreeSet};

use goat2_contracts::{InputSource, ThreadId};
use goat2_host_ports::connectors::google_ai_transfer::workspace_connectors_of;
use serde_json::{Value, json};

use super::Host;
use super::actor::NewInput;
use super::google_ai_transfer::TransferRefusal;
use super::workspace_screen::{ids_in, reduce_entries, reduced};
use super::workspace_taint::WorkspaceSet;
use crate::api::{ErrorCode, SurfaceResult};

/// Stands in for text the receiving chat may not get.
pub(crate) const WITHHELD: &str = "Its text was left out because it may hold Google Workspace data that this chat's AI account may not receive. Open that chat to read it.";

/// Who a tool result goes to.
#[derive(Debug, Clone, Copy)]
pub enum ResultReader<'a> {
    Thread(&'a ThreadId),
    /// Another machine. It cannot say which model reads the answer or remember what it holds.
    OtherMachine,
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
        | "board.read"
        | "board.wait" => true,
        "task.create" | "thread.start" => args.get("mode").and_then(Value::as_str) == Some("wait"),
        "thread.send" => args.get("waitForReply").and_then(Value::as_bool) == Some(true),
        _ => false,
    }
}

impl Host {
    /// True when the thread holds Google Workspace data, or when the host cannot tell. For readers
    /// that skip such a thread altogether. An id without a thread here (an outside MCP client)
    /// holds nothing.
    pub fn may_hold_workspace_data(&self, id: &ThreadId) -> bool {
        self.inner.store.card(id).is_some()
            && goat2_thread_store::off_async_workers(|| {
                self.workspace_data_of(id)
                    .map_or(true, |data| !data.is_empty())
            })
    }

    /// True when the thread holds connectors' data that `reader` does not already hold.
    pub fn holds_more_workspace_data(&self, id: &ThreadId, reader: &ThreadId) -> bool {
        goat2_thread_store::off_async_workers(|| {
            let Ok(data) = self.workspace_data_of(id) else {
                return true;
            };
            !data.is_empty() && !data.is_subset(&self.workspace_data_of(reader).unwrap_or_default())
        })
    }

    /// Lets content of `sources` into the thread, for the model its card names, and marks it. The
    /// turn that sends it checks the model really used.
    pub fn admit_into_thread<'a>(
        &self,
        id: &ThreadId,
        sources: impl IntoIterator<Item = &'a ThreadId>,
    ) -> Result<(), TransferRefusal> {
        goat2_thread_store::off_async_workers(|| {
            let sources = sources.into_iter().filter(|source| *source != id);
            let incoming = self
                .inherited_workspace_data(sources)
                .map_err(|_| TransferRefusal::Unavailable)?;
            self.admit_data(id, incoming.into_iter().collect())
        })
    }

    /// [Self::admit_into_thread] for something the MCP server `server` sent.
    pub fn admit_server_data(&self, id: &ThreadId, server: &str) -> Result<(), TransferRefusal> {
        self.admit_data(id, self.connectors_of_server(server))
    }

    /// The Google Workspace connectors the MCP server `server` stands for.
    pub(crate) fn connectors_of_server(&self, server: &str) -> WorkspaceSet {
        let known = self.known_workspace_servers();
        let connectors = known
            .get(server)
            .cloned()
            .unwrap_or_else(|| workspace_connectors_of(server, None, None));
        connectors.into_iter().map(str::to_owned).collect()
    }

    fn admit_data(&self, id: &ThreadId, incoming: WorkspaceSet) -> Result<(), TransferRefusal> {
        goat2_thread_store::off_async_workers(|| {
            let unavailable = |_| TransferRefusal::Unavailable;
            if incoming.is_empty() {
                return Ok(());
            }
            let own = self.workspace_data_of(id).map_err(unavailable)?;
            let card = self
                .inner
                .store
                .card(id)
                .ok_or(TransferRefusal::Unavailable)?;
            let all = own.union(&incoming).cloned().collect();
            match self.transfer_refusal_for(&all, &card.engine.model_selection) {
                Some(refusal) => Err(refusal),
                None => self.note_workspace_data(id, &incoming).map_err(unavailable),
            }
        })
    }

    /// Why `author` may not write a routine that runs outside its own chat: the prompt would reach
    /// a chat nobody marks.
    pub fn routine_text_refusal(&self, author: &ThreadId) -> Option<SurfaceResult> {
        self.may_hold_workspace_data(author).then(|| {
            SurfaceResult::err(
                ErrorCode::PermissionDenied,
                goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED,
                "This chat holds Google Workspace data, so a routine it writes must run in this chat (bindToCurrentThread: true).",
                false,
            )
        })
    }

    /// What `source` said, for `receiver`, or the notice that it was left out.
    pub(crate) fn relayed_text(
        &self,
        receiver: &ThreadId,
        source: &ThreadId,
        text: String,
    ) -> String {
        match self.admit_into_thread(receiver, [source]) {
            Ok(()) => text,
            Err(_) => WITHHELD.to_owned(),
        }
    }

    /// Admits a message from another thread before any of it is written.
    pub(crate) fn admit_input(
        &self,
        id: &ThreadId,
        input: &NewInput,
    ) -> Result<(), TransferRefusal> {
        let child = match &input.from {
            // The text was checked when it was put together.
            InputSource::Child { .. } if input.text.contains(WITHHELD) => None,
            InputSource::Child { thread_id } => Some(thread_id),
            _ => None,
        };
        let sources = input
            .sender_thread_id
            .iter()
            .chain(input.source.as_ref().map(|source| &source.thread_id))
            .chain(child);
        self.admit_into_thread(id, sources)
    }

    /// A tool result with the text of threads left out whose Workspace data the reader may not get.
    /// A call made to read such text asks for the running model first, and marks the reader.
    pub async fn screen_tool_result(
        &self,
        reader: ResultReader<'_>,
        path: &str,
        args: &Value,
        value: Value,
    ) -> Value {
        let members = if path.starts_with("board.") {
            self.board_member_threads(args, &value).await
        } else {
            BTreeMap::new()
        };
        goat2_thread_store::off_async_workers(|| {
            self.screen_with_members(reader, path, args, value, &members)
        })
    }

    fn screen_with_members(
        &self,
        reader: ResultReader<'_>,
        path: &str,
        args: &Value,
        mut value: Value,
        members: &BTreeMap<String, ThreadId>,
    ) -> Value {
        let held = match reader {
            ResultReader::Thread(id) => self.workspace_data_of(id).unwrap_or_default(),
            ResultReader::OtherMachine => WorkspaceSet::new(),
        };
        let mut seen = BTreeMap::<String, bool>::new();
        // None: could not be read, so it stays hidden whatever the reader may get.
        let mut incoming = Some(WorkspaceSet::new());
        let mut is_hidden = |id: &str| {
            if let Some(known) = seen.get(id) {
                return *known;
            }
            let thread = members.get(id).cloned().unwrap_or_else(|| id.into());
            let own = matches!(reader, ResultReader::Thread(reader) if *reader == thread);
            let local = (self.inner.store.card(&thread)).is_some_and(|card| card.machine.is_none());
            let hidden = !own
                && local
                && match self.workspace_data_of(&thread) {
                    Ok(data) if data.is_subset(&held) => false,
                    Ok(data) => {
                        if let Some(incoming) = &mut incoming {
                            incoming.extend(data);
                        }
                        true
                    }
                    Err(_) => {
                        incoming = None;
                        true
                    }
                };
            seen.insert(id.to_owned(), hidden);
            hidden
        };
        let mut hidden = BTreeSet::new();
        // The whole result is about a thread named in the call or outside any list.
        let mut about_hidden = false;
        ids_in(args, false, &mut |id, _| about_hidden |= is_hidden(id));
        ids_in(&value, false, &mut |id, in_list| {
            if is_hidden(id) {
                about_hidden |= !in_list;
                hidden.insert(id.to_owned());
            }
        });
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
        let refusal = match (reader, incoming) {
            (ResultReader::Thread(id), Some(incoming)) if asks_for_content(path, args) => {
                match self.running_model_refusal(id, &incoming, true) {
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

    /// The thread behind each member id of the board a call is about: posts name members only.
    async fn board_member_threads(
        &self,
        args: &Value,
        value: &Value,
    ) -> BTreeMap<String, ThreadId> {
        let mut boards = BTreeSet::new();
        for source in [args, value] {
            ids_in(source, false, &mut |id, _| {
                if id.starts_with("brd_") {
                    boards.insert(id.to_owned());
                }
            });
        }
        let mut threads = BTreeMap::new();
        for board in boards {
            let id = goat2_contracts::BoardId(board);
            let found = self.board().with_store(move |st| st.member_threads(&id));
            for (member, thread) in found.await.unwrap_or_default() {
                threads.insert(member.as_str().to_owned(), thread);
            }
        }
        threads
    }
}

#[cfg(test)]
#[path = "workspace_relay_tests.rs"]
mod tests;

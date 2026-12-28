//! Google Workspace data on its way from one thread to another reader: messages, child results,
//! tool results and other machines. The reader is checked first, then marked, then gets the content.
//! A refused reader gets nothing and is not marked.

use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use std::collections::BTreeMap;

use goat2_contracts::{InputSource, ThreadId};
pub use goat2_host_ports::core::workspace_screen::ResultReader;
use goat2_host_ports::core::workspace_screen::{WorkspaceThreads, boards_in, screen_result};
use serde_json::Value;

pub(crate) use goat2_host_peer::rpc::WITHHELD;

use super::Host;
use super::actor::NewInput;
use super::google_ai_transfer::TransferRefusal;
use super::workspace_taint::{TaintUnavailable, WorkspaceSet};
use crate::api::{ErrorCode, SurfaceResult};

impl WorkspaceThreads for Host {
    fn held(&self, id: &ThreadId) -> Option<Result<WorkspaceSet, TaintUnavailable>> {
        match self.inner.store.card(id) {
            Some(card) => card.machine.is_none().then(|| self.workspace_data_of(id)),
            None => self.left_workspace_data(id).map(Ok),
        }
    }
    fn may_run(&self, id: &ThreadId, held: &WorkspaceSet) -> bool {
        self.running_model_refusal(id, held, false).is_none()
    }
    fn admit_running(
        &self,
        id: &ThreadId,
        incoming: &WorkspaceSet,
        from: &[ThreadId],
    ) -> Option<TransferRefusal> {
        self.admit_to_running_model(id, incoming, from)
    }
    fn is_checked(&self, id: &ThreadId) -> bool {
        self.checks_workspace_transfer(id)
    }
}

impl Host {
    /// Why `author` may not write a routine that runs outside its own chat: the prompt would reach
    /// a chat nobody marks.
    pub fn routine_text_refusal(&self, author: &ThreadId) -> Option<SurfaceResult> {
        self.keeps_workspace_data(author).then(|| {
            SurfaceResult::err(
                ErrorCode::PermissionDenied,
                goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED,
                "This chat holds Google Workspace data, so a routine it writes must run in this chat (bindToCurrentThread: true).",
                false,
            )
        })
    }

    /// Admits what a child reports at its end. Refused, the parent still learns that it ended, and how.
    pub(crate) fn admit_child_outcome(&self, id: &ThreadId, end: &mut super::ChildOutcome) -> bool {
        let admitted = self.admit_into_thread(id, [&end.child_thread_id]).is_ok();
        if !admitted {
            end.summary = WITHHELD.to_owned();
        }
        admitted
    }

    /// Says that the host wrote the next input with this id without its child's words.
    pub(crate) fn note_withheld(&self, receiver: &ThreadId, client_request_id: &str) {
        self.runtime_update(receiver, |rt| {
            rt.withheld_inputs.insert(client_request_id.to_owned());
        });
    }

    /// The parent's wake for a child's end, noted when the child's words were left out.
    pub(crate) fn child_wake(
        &self,
        parent: &ThreadId,
        end: &super::ChildOutcome,
        child_title: &str,
        admitted: bool,
    ) -> NewInput {
        let wake = super::actor::wake_input(end, child_title);
        if !admitted {
            self.note_withheld(parent, &wake.client_request_id);
        }
        wake
    }

    fn take_withheld(&self, receiver: &ThreadId, client_request_id: &str) -> bool {
        let mut noted = false;
        self.runtime_update(receiver, |rt| {
            noted = rt.withheld_inputs.remove(client_request_id);
        });
        noted
    }

    /// Admits a message from another thread before any of it is written.
    pub(crate) fn admit_input(
        &self,
        id: &ThreadId,
        input: &NewInput,
    ) -> Result<(), TransferRefusal> {
        let child = match &input.from {
            // The host itself left the child's words out of this input.
            InputSource::Child { .. } if self.take_withheld(id, &input.client_request_id) => None,
            InputSource::Child { thread_id } => Some(thread_id),
            _ => None,
        };
        // A result the thread waits for, or a fork the person merges back, is asked for. A message is not.
        let asked_for = (input.source.as_ref().map(|source| &source.thread_id))
            .into_iter()
            .chain(child);
        self.admit_from_senders(
            id,
            input.sender_thread_id.iter().filter(|s| Some(*s) != child),
        )?;
        self.admit_into_thread(id, asked_for)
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
            screen_result(self, reader, path, args, value, &members)
        })
    }

    /// The thread behind each member id of the board a call is about: posts name members only.
    async fn board_member_threads(
        &self,
        args: &Value,
        value: &Value,
    ) -> BTreeMap<String, ThreadId> {
        let mut threads = BTreeMap::new();
        for board in boards_in(args, value) {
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

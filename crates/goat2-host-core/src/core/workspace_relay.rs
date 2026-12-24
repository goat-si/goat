//! Google Workspace data on its way from one thread to another reader: messages, child results,
//! tool results and other machines. The reader is checked first, then marked, then gets the content.
//! A refused reader gets nothing and is not marked.

use std::collections::BTreeMap;

use goat2_contracts::{InputSource, ThreadId};
use goat2_host_ports::core::google_ai_transfer::connectors_of_server;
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
    fn admit_running(&self, id: &ThreadId, incoming: &WorkspaceSet) -> Option<TransferRefusal> {
        self.running_model_refusal(id, incoming, true)
    }
}

impl Host {
    /// True when the thread holds Google Workspace data, or when the host cannot tell. For readers
    /// that skip such a thread altogether. An id without a thread here (an outside MCP client)
    /// holds nothing.
    pub fn may_hold_workspace_data(&self, id: &ThreadId) -> bool {
        if self.inner.store.card(id).is_none() {
            return self.left_workspace_data(id).is_some();
        }
        goat2_thread_store::off_async_workers(|| {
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
        connectors_of_server(&self.known_workspace_servers(), server)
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

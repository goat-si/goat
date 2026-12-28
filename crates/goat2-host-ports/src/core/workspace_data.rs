//! What the chats of a host hold of Google Workspace data, and which of it may go where: the rules a
//! host keeps for its own chats, over its store, its connector records and its settings.
//!
//! A chat's set lives in its own log and is written before the data arrives. Only a person takes
//! something off it, after a fresh look. A reader is checked first, then marked, then gets the
//! content. A refused reader gets nothing and is not marked.

use goat2_contracts::{
    GoogleWorkspaceData, GoogleWorkspaceMark, GoogleWorkspaceMarkBasis as Basis,
    GoogleWorkspaceMarkFinding, GoogleWorkspaceMarkReview, GoogleWorkspaceMarkReviewRequest,
    HostSettings, LogEvent, ModelSelection, RuntimeMode, ThreadCard, ThreadCursor, ThreadId,
    TurnItem,
};
use goat2_host_connectors::ConnectorService;
use goat2_host_connectors::google_ai_transfer::{
    KnownServers, WORKSPACE_CONNECTORS, unchecked_connectors_in_item,
};
use goat2_host_peer::rpc::WITHHELD;
use goat2_host_store::{StoreResult, ThreadStore, card_cursor, off_async_workers};

use super::google_ai_transfer::{
    TaintUnavailable, TransferRefusal, WorkspaceSet, connectors_of_server, known_workspace_servers,
    review_workspace_data, scan_workspace_data, workspace_data_event,
};
use crate::api::WorkspaceMarkError;

/// How many chats the list of marks names, the latest first.
const LISTED: usize = 200;
/// Looks again when the chat went on while it was looked through.
const TRIES: usize = 5;

pub trait WorkspaceData {
    fn threads(&self) -> &dyn ThreadStore;
    /// The connector records, when this host has them.
    fn connector_service(&self) -> Option<&ConnectorService>;
    fn host_settings(&self) -> HostSettings;
    /// Writes to the chat's log and tells whoever follows it.
    fn write_lines(&self, id: &ThreadId, lines: Vec<LogEvent>) -> StoreResult<()>;
    /// [Self::write_lines] unless the chat went on since `expected`. False when it did.
    fn write_lines_if(
        &self,
        id: &ThreadId,
        expected: &ThreadCursor,
        lines: Vec<LogEvent>,
    ) -> StoreResult<bool>;
    /// Why data of these connectors may not go to the selected provider now.
    fn data_refusal(
        &self,
        data: &WorkspaceSet,
        selection: &ModelSelection,
    ) -> Option<TransferRefusal>;

    /// Whether the policy may stop what this thread holds, or what comes to it. Full access never does
    /// unless a person turned that on. A mode this build does not know, and a thread that is gone, count
    /// as restricted. Marks are written either way.
    fn checks_workspace_transfer(&self, id: &ThreadId) -> bool {
        self.checks_card(self.threads().card(id).as_ref())
    }

    /// [Self::checks_workspace_transfer] for a card that was read before.
    fn checks_card(&self, card: Option<&ThreadCard>) -> bool {
        let full_access =
            card.is_some_and(|card| card.engine.runtime_mode == RuntimeMode::FullAccess);
        !full_access
            || self
                .host_settings()
                .enforce_workspace_transfer_in_full_access
    }

    /// Whether what comes to this thread is not checked, once mark has recorded it. Asked again after
    /// that: whoever turns the check on, or changes the mode, then looks for marked runs to end. So
    /// either that look sees the mark, or this sees the change.
    fn is_free_once_marked(&self, id: &ThreadId, mark: impl FnOnce()) -> bool {
        if self.checks_workspace_transfer(id) {
            return false;
        }
        off_async_workers(mark);
        !self.checks_workspace_transfer(id)
    }

    /// The connectors whose data the thread holds. A thread older than the recorded set is looked
    /// through once, with the threads its content came from, and the answer is saved. Reads files:
    /// call it off the async threads when the thread may be old.
    fn workspace_data_of(&self, id: &ThreadId) -> Result<WorkspaceSet, TaintUnavailable> {
        let Some(fold) = self.threads().fold(id) else {
            return self.left_workspace_data(id).ok_or(TaintUnavailable);
        };
        if let Some(known) = fold.google_workspace_connectors {
            return Ok(known.into_iter().collect());
        }
        let store = self.threads();
        let connectors = self.connector_service();
        let found = scan_workspace_data(store, &self.known_workspace_servers(), connectors, id)?;
        self.write_lines(id, vec![workspace_data_event(&found, true)])
            .map_err(|_| TaintUnavailable)?;
        Ok(found)
    }

    /// Records that a tool of the thread is about to bring data of these connectors. Nothing may be
    /// delivered when this fails.
    fn note_workspace_data(
        &self,
        id: &ThreadId,
        incoming: &WorkspaceSet,
    ) -> Result<(), TaintUnavailable> {
        self.note_data_from(id, incoming, &[])
    }

    /// [Self::note_workspace_data] for data that comes with something from these chats.
    fn note_data_from(
        &self,
        id: &ThreadId,
        incoming: &WorkspaceSet,
        from: &[ThreadId],
    ) -> Result<(), TaintUnavailable> {
        if incoming.is_empty() {
            return Ok(());
        }
        // An older chat gets its first answer before the arrival is written. A look that began before
        // and ends after it can then only add to the set.
        let known = self.workspace_data_of(id)?;
        let consents = (self.connector_service()).map(|svc| &svc.transfer_consents);
        // A connector can be on the mark without a line that says how its data came in, and a person may
        // take such a one off. So the first arrival is written even when the mark has it already.
        let sources: Vec<&str> = from.iter().map(ThreadId::as_str).collect();
        let is_written = |connector: &String| {
            known.contains(connector)
                && consents
                    .is_none_or(|consents| consents.has_noted(id.as_str(), connector, &sources))
        };
        if incoming.iter().all(is_written) {
            return Ok(());
        }
        let line = LogEvent::GoogleWorkspaceData(GoogleWorkspaceData {
            connectors: incoming.iter().cloned().collect(),
            from_thread_ids: from.to_vec(),
            ..GoogleWorkspaceData::default()
        });
        self.write_lines(id, vec![line])
            .map_err(|_| TaintUnavailable)?;
        if let Some(consents) = consents {
            consents.set_noted(id.as_str(), incoming, &sources);
        }
        if incoming.iter().all(|connector| known.contains(connector)) {
            return Ok(());
        }
        if let Some(svc) = self.connector_service() {
            svc.transfer_consents.note_change();
        }
        Ok(())
    }

    /// [Self::note_data_from] where the policy does not stop the data: a mark that cannot be written
    /// does not hold it back.
    fn note_arrival(&self, id: &ThreadId, incoming: &WorkspaceSet, from: &[ThreadId]) {
        if self.note_data_from(id, incoming, from).is_err() {
            tracing::warn!(thread = %id, "Google Workspace data that came in was not recorded");
        }
    }

    /// What this thread holds. One that cannot be looked through counts as holding everything.
    fn data_of_source(&self, source: &ThreadId) -> WorkspaceSet {
        let every = || WORKSPACE_CONNECTORS.map(str::to_owned).to_vec();
        let held = self.inherited_workspace_data([source]);
        held.unwrap_or_else(|_| every()).into_iter().collect()
    }

    /// Marks a thread that the policy does not stop with what comes from each of these.
    fn note_arrivals_from<'a>(
        &self,
        id: &ThreadId,
        sources: impl IntoIterator<Item = &'a ThreadId>,
    ) {
        for source in sources {
            self.note_arrival(
                id,
                &self.data_of_source(source),
                std::slice::from_ref(source),
            );
        }
    }

    /// Marks the thread when an engine reports a Google Workspace tool of a server it loaded itself.
    /// The answer may already be in the session, so this only protects what follows.
    fn note_workspace_item(&self, id: &ThreadId, item: &TurnItem) {
        let found = unchecked_connectors_in_item(item, &self.known_workspace_servers());
        if !found.is_empty() && off_async_workers(|| self.note_workspace_data(id, &found)).is_err()
        {
            tracing::warn!(thread = %id, "Google Workspace data of a tool call was not recorded");
        }
    }

    /// The starting set of a thread made from these threads. Empty for a thread made from none.
    fn inherited_workspace_data<'a>(
        &self,
        sources: impl IntoIterator<Item = &'a ThreadId>,
    ) -> Result<Vec<String>, TaintUnavailable> {
        let mut set = WorkspaceSet::new();
        for source in sources {
            // A source on another machine has no log here to read.
            match self.threads().card(source) {
                Some(card) if card.machine.is_some() => {}
                Some(card) => match self.workspace_data_of(source) {
                    Ok(held) => set.extend(held),
                    // Full access is not stopped: what cannot be looked through counts as everything.
                    // Asked of the card read above, since the store drops a chat it could not read.
                    Err(_) if !self.checks_card(Some(&card)) => {
                        set.extend(WORKSPACE_CONNECTORS.map(str::to_owned));
                    }
                    Err(unavailable) => return Err(unavailable),
                },
                None => set.extend(self.left_workspace_data(source).unwrap_or_default()),
            }
        }
        Ok(set.into_iter().collect())
    }

    /// What a deleted chat, or an artifact without its chat, held. None when nothing is known of it.
    fn left_workspace_data(&self, id: &ThreadId) -> Option<WorkspaceSet> {
        let left = (self.connector_service()?.transfer_consents).left_behind(id.as_str());
        (!left.is_empty()).then_some(left)
    }

    /// Keeps the chat's set for what outlives it, before it is deleted. One that cannot be looked
    /// through counts as holding everything, so a damaged chat can still be deleted.
    fn leave_workspace_data(
        &self,
        id: &ThreadId,
        held: Result<WorkspaceSet, TaintUnavailable>,
    ) -> Result<(), TaintUnavailable> {
        let all = || WORKSPACE_CONNECTORS.map(str::to_owned).into();
        let held = held.unwrap_or_else(|_| all());
        if held.is_empty() {
            return Ok(());
        }
        let svc = self.connector_service().ok_or(TaintUnavailable)?;
        (svc.transfer_consents.note_left_behind(id.as_str(), &held)).map_err(|_| TaintUnavailable)
    }

    /// Configured servers that point at Google Workspace, whatever they are called.
    fn known_workspace_servers(&self) -> KnownServers {
        known_workspace_servers(&self.host_settings(), self.connector_service())
    }

    /// True when the thread holds Google Workspace data, or when the host cannot tell. For readers
    /// that skip such a thread altogether. An id without a thread here (an outside MCP client)
    /// holds nothing.
    fn may_hold_workspace_data(&self, id: &ThreadId) -> bool {
        if self.threads().card(id).is_none() {
            return self.left_workspace_data(id).is_some();
        }
        off_async_workers(|| {
            self.workspace_data_of(id)
                .map_or(true, |data| !data.is_empty())
        })
    }

    /// True when what the thread says must not leave for a reader GOAT knows nothing about: another
    /// machine, a cloud session, memory that every chat reads. Never so in full access, unless a
    /// person turned the check on there.
    fn keeps_workspace_data(&self, id: &ThreadId) -> bool {
        self.checks_workspace_transfer(id) && self.may_hold_workspace_data(id)
    }

    /// True when the thread holds connectors' data that `reader` does not already hold and may not get
    /// by the way. A reader in full access gets it and is marked.
    fn withholds_from(&self, id: &ThreadId, reader: &ThreadId) -> bool {
        off_async_workers(|| {
            if !self.checks_workspace_transfer(reader) {
                // Turned on meanwhile: the mark just written must not pass for data it had before.
                return !self.is_free_once_marked(reader, || self.note_arrivals_from(reader, [id]));
            }
            let Ok(data) = self.workspace_data_of(id) else {
                return true;
            };
            !data.is_empty() && !data.is_subset(&self.workspace_data_of(reader).unwrap_or_default())
        })
    }

    /// Lets content of `sources` that the thread asked for into it, for the model its card names, and
    /// marks it. The turn that sends it checks the model really used.
    fn admit_into_thread<'a>(
        &self,
        id: &ThreadId,
        sources: impl IntoIterator<Item = &'a ThreadId>,
    ) -> Result<(), TransferRefusal> {
        off_async_workers(|| {
            let sources: Vec<&ThreadId> = sources.into_iter().filter(|s| *s != id).collect();
            let mark = || self.note_arrivals_from(id, sources.iter().copied());
            if self.is_free_once_marked(id, mark) {
                return Ok(());
            }
            let incoming = self
                .inherited_workspace_data(sources.iter().copied())
                .map_err(|_| TransferRefusal::Unavailable)?;
            let from: Vec<ThreadId> = sources.into_iter().cloned().collect();
            self.admit_data(id, incoming.into_iter().collect(), &from)
        })
    }

    /// [Self::admit_into_thread] for text that `senders` put into the thread. A sender whose own mode
    /// is checked stays checked: it cannot get its data out through a chat in full access.
    fn admit_from_senders<'a>(
        &self,
        id: &ThreadId,
        senders: impl IntoIterator<Item = &'a ThreadId>,
    ) -> Result<(), TransferRefusal> {
        off_async_workers(|| {
            let senders: Vec<&ThreadId> = senders.into_iter().filter(|s| *s != id).collect();
            if !self.checks_workspace_transfer(id) {
                let checked = (senders.iter().copied())
                    .filter(|sender| self.checks_workspace_transfer(sender));
                let data = self
                    .inherited_workspace_data(checked)
                    .map_err(|_| TransferRefusal::Unavailable)?;
                let card = (self.threads().card(id)).ok_or(TransferRefusal::Unavailable)?;
                let to = &card.engine.model_selection;
                if let Some(refusal) = self.data_refusal(&data.into_iter().collect(), to) {
                    return Err(refusal);
                }
            }
            self.admit_into_thread(id, senders)
        })
    }

    /// [Self::admit_into_thread] for something the MCP server `server` sent.
    fn admit_server_data(&self, id: &ThreadId, server: &str) -> Result<(), TransferRefusal> {
        self.admit_data(id, self.connectors_of_server(server), &[])
    }

    /// The Google Workspace connectors the MCP server `server` stands for.
    fn connectors_of_server(&self, server: &str) -> WorkspaceSet {
        connectors_of_server(&self.known_workspace_servers(), server)
    }

    fn admit_data(
        &self,
        id: &ThreadId,
        incoming: WorkspaceSet,
        from: &[ThreadId],
    ) -> Result<(), TransferRefusal> {
        off_async_workers(|| {
            let unavailable = |_| TransferRefusal::Unavailable;
            if incoming.is_empty() {
                return Ok(());
            }
            if self.is_free_once_marked(id, || self.note_arrival(id, &incoming, from)) {
                return Ok(());
            }
            let own = self.workspace_data_of(id).map_err(unavailable)?;
            let card = self
                .threads()
                .card(id)
                .ok_or(TransferRefusal::Unavailable)?;
            let all = own.union(&incoming).cloned().collect();
            match self.data_refusal(&all, &card.engine.model_selection) {
                Some(refusal) => Err(refusal),
                None => (self.note_data_from(id, &incoming, from)).map_err(unavailable),
            }
        })
    }

    /// What `source` said, for `receiver`, or the notice that it was left out.
    fn relayed_text(&self, receiver: &ThreadId, source: &ThreadId, text: String) -> String {
        match self.admit_into_thread(receiver, [source]) {
            Ok(()) => text,
            Err(_) => WITHHELD.to_owned(),
        }
    }

    /// Whether a connector call's arguments, or what its server asks a model, may go to this background model.
    fn may_review_call(&self, id: &ThreadId, server: &str, receiver: &ModelSelection) -> bool {
        if !self.checks_workspace_transfer(id) {
            return true;
        }
        off_async_workers(|| {
            let Ok(mut data) = self.workspace_data_of(id) else {
                return false;
            };
            data.extend(self.connectors_of_server(server));
            self.data_refusal(&data, receiver).is_none()
        })
    }

    /// Why the thread's content may not go to the selected provider now. A side chat also sends its
    /// parent's text on every turn, so the parent's data counts and is recorded once allowed.
    fn thread_transfer_refusal(
        &self,
        id: &ThreadId,
        selection: &ModelSelection,
    ) -> Option<TransferRefusal> {
        off_async_workers(|| {
            let parent = self.threads().card(id).and_then(|card| card.side_chat_of);
            if self.is_free_once_marked(id, || self.note_arrivals_from(id, &parent)) {
                return None;
            }
            let Ok(own) = self.workspace_data_of(id) else {
                return Some(TransferRefusal::Unavailable);
            };
            let Ok(incoming) = self.inherited_workspace_data(&parent) else {
                return Some(TransferRefusal::Unavailable);
            };
            let incoming: WorkspaceSet = incoming.into_iter().collect();
            let from: Vec<ThreadId> = parent.into_iter().collect();
            let all = own.union(&incoming).cloned().collect();
            self.data_refusal(&all, selection).or_else(|| {
                self.note_data_from(id, &incoming, &from)
                    .is_err()
                    .then_some(TransferRefusal::Unavailable)
            })
        })
    }

    /// The marked chats of this machine that the mark limits, the latest first.
    fn workspace_marks(&self) -> Vec<GoogleWorkspaceMark> {
        off_async_workers(|| {
            let mut cards = self.threads().cards();
            cards.retain(|card| card.machine.is_none());
            cards.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
            let marked = cards.into_iter().filter_map(|card| {
                let fold = self.threads().fold(&card.id)?;
                let connectors = fold.google_workspace_connectors?;
                let limits = !connectors.is_empty() && self.checks_workspace_transfer(&card.id);
                limits.then_some(GoogleWorkspaceMark {
                    thread_id: card.id,
                    title: card.title,
                    connectors,
                })
            });
            marked.take(LISTED).collect()
        })
    }

    /// Looks through the chat's history again, and takes off what the person asks for when it holds up.
    /// The chat's own line says so, and the lines that marked it stay.
    fn review_workspace_mark(
        &self,
        request: &GoogleWorkspaceMarkReviewRequest,
    ) -> Result<GoogleWorkspaceMarkReview, WorkspaceMarkError> {
        let id = &request.thread_id;
        off_async_workers(|| {
            for _ in 0..TRIES {
                let card = (self.threads().card(id))
                    .filter(|card| card.machine.is_none())
                    .ok_or(WorkspaceMarkError::UnknownThread)?;
                let marked = self
                    .workspace_data_of(id)
                    .map_err(|_| WorkspaceMarkError::Unavailable)?;
                let review = self.look_again(id, &marked)?;
                let is_kept = |connector: &String| {
                    let mut findings = review.findings.iter();
                    let finding = findings.find(|finding| finding.connector_id == *connector);
                    finding.is_some_and(|finding| match finding.basis {
                        Basis::NotFound => false,
                        Basis::Unproven => !request.accept_unproven,
                        Basis::UsedHere | Basis::Received => true,
                    })
                };
                if request.clear.iter().any(is_kept) {
                    return Err(WorkspaceMarkError::Kept(review));
                }
                let cleared: Vec<String> = (marked.iter())
                    .filter(|connector| request.clear.contains(connector))
                    .cloned()
                    .collect();
                if cleared.is_empty() {
                    return Ok(review);
                }
                // Refused when anything was written since the card was read, so nothing that came in
                // while the history was looked through can be cleared with it.
                let expected = card_cursor(&card);
                let line = LogEvent::GoogleWorkspaceData(GoogleWorkspaceData {
                    cleared: cleared.clone(),
                    ..GoogleWorkspaceData::default()
                });
                let written = (self.write_lines_if(id, &expected, vec![line]))
                    .map_err(|_| WorkspaceMarkError::Unavailable)?;
                if !written {
                    continue;
                }
                if let Some(svc) = self.connector_service() {
                    svc.transfer_consents.note_change();
                }
                let mut left = review;
                left.findings
                    .retain(|finding| !cleared.contains(&finding.connector_id));
                return Ok(left);
            }
            Err(WorkspaceMarkError::Unavailable)
        })
    }

    fn look_again(
        &self,
        id: &ThreadId,
        marked: &WorkspaceSet,
    ) -> Result<GoogleWorkspaceMarkReview, WorkspaceMarkError> {
        let store = self.threads();
        let connectors = self.connector_service();
        let servers = self.known_workspace_servers();
        let found = review_workspace_data(store, &servers, connectors, id, marked)
            .map_err(|_| WorkspaceMarkError::Unavailable)?;
        let findings = found
            .into_iter()
            .map(|finding| GoogleWorkspaceMarkFinding {
                connector_id: finding.connector,
                basis: finding.basis,
                source_title: (finding.source.as_ref())
                    .and_then(|source| Some(store.card(source)?.title)),
                source_thread_id: finding.source,
            })
            .collect();
        Ok(GoogleWorkspaceMarkReview {
            thread_id: id.clone(),
            findings,
        })
    }
}

#[cfg(test)]
#[path = "workspace_data_tests.rs"]
mod tests;

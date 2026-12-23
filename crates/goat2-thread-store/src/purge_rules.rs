//! What a confirmed connector purge does to each line of a thread's log. Pure: no file is touched
//! here ([crate::Store::purge_connector_data] rewrites the folder with these rules).
//!
//! Every line keeps its seq and its time. Lines before the start change only where they name an
//! epoch or an engine session that the purge replaces. From the start on, everything a person did
//! not write is replaced by a tombstone.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use goat2_contracts::{BranchExecutionMode, NativeItemRef, NativeRefStrength, UserInputQuestion};

use crate::contract::*;

/// One thread's part of a confirmed purge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectorPurge {
    /// The Google Workspace connector named on every tombstone.
    pub connector_id: String,
    /// The first affected line. None: nothing in this thread is affected, and only the epochs and
    /// engine sessions it names are replaced (a fork of an affected thread).
    pub start_seq: Option<u64>,
    /// The last line the person's confirmation covers. Later lines keep their content.
    pub cutoff_seq: u64,
    /// The log's epoch afterwards, fixed before the first file changes so that a resumed purge
    /// writes the same one.
    pub new_epoch: Epoch,
    /// Old and new epoch of every thread this purge rewrites.
    pub epochs: BTreeMap<ThreadId, (Epoch, Epoch)>,
    /// Engine sessions the purge deletes: no line may name one afterwards, or it could be resumed.
    pub engine_sessions: BTreeSet<String>,
}

impl ConnectorPurge {
    pub(crate) fn covers(&self, seq: u64) -> bool {
        self.start_seq.is_some_and(|start| seq >= start) && seq <= self.cutoff_seq
    }

    fn relink(&self, thread: &ThreadId, epoch: &mut Epoch) {
        if let Some((old, new)) = self.epochs.get(thread)
            && epoch == old
        {
            *epoch = new.clone();
        }
    }

    fn relink_fork(&self, fork: &mut ForkedFrom) {
        if let Some(epoch) = fork.epoch.as_mut() {
            self.relink(&fork.thread_id, epoch);
        }
    }

    fn drop_session(&self, covered: bool, engine_ref: &mut Option<EngineRef>) {
        if engine_ref
            .as_ref()
            .is_some_and(|held| covered || self.engine_sessions.contains(&held.id))
        {
            *engine_ref = None;
        }
    }

    /// Epochs and engine sessions in a card, wherever its line stands.
    pub(crate) fn relink_card(&self, card: &mut ThreadCard) {
        if let Some(fork) = card.forked_from.as_mut() {
            self.relink_fork(fork);
        }
        self.drop_session(false, &mut card.engine_ref);
    }
}

/// The rules with what they must remember from line to line.
pub(crate) struct Rules<'a> {
    pub purge: &'a ConnectorPurge,
    /// Inputs whose text was removed: a later edit of one goes too.
    removed_inputs: HashSet<InputId>,
}

fn gone() -> String {
    CONNECTOR_DISCONNECT_TOMBSTONE_TEXT.to_owned()
}

/// Whether a person wrote this input. An agent can send with the source `user`, so the author, the
/// sender and the way it came in all count.
fn written_by_person(input: &InputAccepted) -> bool {
    input.from.is_human()
        && input.sender_thread_id.is_none()
        && !matches!(input.created_by, Some(Actor::Agent | Actor::System))
        && !matches!(input.creation_source, Some(CreationSource::Mcp))
}

fn chosen_by_person(source: Option<&TitleSource>) -> bool {
    matches!(source, Some(TitleSource::Person))
}

impl<'a> Rules<'a> {
    pub fn new(purge: &'a ConnectorPurge) -> Self {
        Self {
            purge,
            removed_inputs: HashSet::new(),
        }
    }

    /// Apply the purge to one event at `seq`. A checkpoint is not handled here: the caller builds
    /// it again from the replayed state.
    pub fn apply(&mut self, seq: u64, event: &mut LogEvent) {
        let covered = self.purge.covers(seq);
        self.relink_event(covered, event);
        if covered {
            self.remove(event);
        }
    }

    fn relink_event(&self, covered: bool, event: &mut LogEvent) {
        let purge = self.purge;
        match event {
            LogEvent::ThreadCreated(e) => {
                if let Some(fork) = e.forked_from.as_mut() {
                    purge.relink_fork(fork);
                }
                purge.drop_session(covered, &mut e.engine_ref);
            }
            LogEvent::ThreadChanged(e) => {
                if let Some(Some(fork)) = e.forked_from.as_mut() {
                    purge.relink_fork(fork);
                }
            }
            LogEvent::ChildReported(e) => {
                purge.relink(&e.child_thread_id, &mut e.child_cursor.epoch);
            }
            LogEvent::InputAccepted(e) => {
                if let Some(source) = e.source.as_mut() {
                    purge.relink(&source.thread_id, &mut source.epoch);
                }
            }
            LogEvent::RunStarted(e) => purge.drop_session(covered, &mut e.engine_ref),
            LogEvent::BranchSwitched(e) => {
                let had = e.engine_ref.is_some();
                purge.drop_session(covered, &mut e.engine_ref);
                if had && e.engine_ref.is_none() {
                    e.execution_mode = if e.active_head_run_id.is_some() {
                        BranchExecutionMode::ContextCarryover
                    } else {
                        BranchExecutionMode::FreshRoot
                    };
                }
            }
            _ => {}
        }
    }

    fn remove(&mut self, event: &mut LogEvent) {
        match event {
            // A thread another thread made got its title from that thread's agent.
            LogEvent::ThreadCreated(e) if e.parent.is_some() || e.launched_by.is_some() => {
                e.title = gone();
            }
            LogEvent::ThreadChanged(e) => {
                if e.title.is_some()
                    && !chosen_by_person(e.title_source.as_ref().and_then(Option::as_ref))
                {
                    e.title = None;
                    e.title_source = None;
                }
                e.title_regeneration = None;
                e.last_title_regeneration = None;
                if let Some(Some(report)) = e.report.as_mut() {
                    report.summary = gone();
                }
            }
            LogEvent::InputAccepted(e) if !written_by_person(e) => {
                self.removed_inputs.insert(e.input_id.clone());
                e.text = gone();
                e.attachments.clear();
                e.context_records.clear();
            }
            LogEvent::InputChanged(e)
                if e.text.is_some() && self.removed_inputs.contains(&e.input_id) =>
            {
                e.text = Some(gone());
            }
            LogEvent::ItemCompleted(e) => {
                let removed = purge_item(&mut e.item, &self.purge.connector_id);
                if removed {
                    e.engine_locator = None;
                    e.blob = None;
                }
            }
            LogEvent::RequestOpened(e) => {
                e.summary = gone();
                e.context = None;
                e.restart_questions = None;
                e.code_cell_approval = None;
                for option in e.options.iter_mut().flatten() {
                    option.label = gone();
                    option.consequence = gone();
                }
                if let Some(item) = e.item.as_mut() {
                    purge_item(item, &self.purge.connector_id);
                }
            }
            LogEvent::RunFinished(e) => e.reason = None,
            LogEvent::ChildStarted(e) => e.task = gone(),
            LogEvent::ChildReported(e) => e.summary = gone(),
            LogEvent::UserNotified(e) => e.text = gone(),
            // A person's words (inputs, answers) stay. So does goal text, whose author the log does
            // not record: the preview reports it.
            _ => {}
        }
    }
}

fn purge_questions(questions: &mut [UserInputQuestion]) {
    for question in questions {
        question.header = gone();
        question.question = gone();
        question.initial_answer = None;
        for option in &mut question.options {
            option.label = gone();
            option.description = gone();
            option.value = None;
            option.preview = None;
        }
    }
}

/// Replace what an item says by the tombstone. The id, order, times and status stay, and so does
/// the type where it has a text of its own; other rows become a tool row without any data. Returns
/// false for an item that stays as it is.
fn purge_item(item: &mut TurnItem, connector_id: &str) -> bool {
    match &mut item.body {
        // Ids and times only, or a person's own words.
        TurnItemBody::ThreadCreated { .. } => return false,
        TurnItemBody::UserMessage {
            created_by,
            creation_source,
            sender_thread_id,
            text,
            attachments,
            ..
        } => {
            if sender_thread_id.is_none()
                && !matches!(created_by, Actor::Agent | Actor::System)
                && *creation_source != CreationSource::Mcp
            {
                return false;
            }
            *text = gone();
            attachments.clear();
        }
        TurnItemBody::AssistantMessage {
            text, attachments, ..
        } => {
            *text = gone();
            *attachments = None;
        }
        TurnItemBody::Reasoning { text, .. } => *text = gone(),
        TurnItemBody::ProposedPlan { markdown, .. } => *markdown = gone(),
        TurnItemBody::TodoList {
            steps, explanation, ..
        } => {
            for step in steps {
                step.text = gone();
            }
            *explanation = None;
        }
        TurnItemBody::UserInputRequest { questions, .. } => purge_questions(questions),
        TurnItemBody::ApprovalRequest {
            prompt,
            reason,
            options,
            ..
        } => {
            *prompt = Some(gone());
            *reason = None;
            for option in options.iter_mut().flatten() {
                option.label = gone();
                option.warning = None;
            }
        }
        TurnItemBody::Compaction { summary, .. } | TurnItemBody::Handoff { summary, .. } => {
            *summary = Some(gone());
        }
        TurnItemBody::SystemNotice { message, .. } => *message = gone(),
        TurnItemBody::Subagent {
            prompt,
            progress,
            result,
            ..
        } => {
            *prompt = gone();
            *progress = None;
            *result = Some(gone());
        }
        body => {
            let tool_name = match &mut *body {
                TurnItemBody::DynamicTool { tool_name, .. } => tool_name.take(),
                other => Some(other.type_tag().to_owned()),
            };
            *body = TurnItemBody::DynamicTool {
                tool_name,
                input: serde_json::Value::Null,
                output: None,
                output_omitted: Some(true),
                tool_summary: Some(gone()),
                output_meta: None,
            };
        }
    }
    item.title = None;
    item.native_item_ref = Some(NativeItemRef {
        driver: CONNECTOR_DISCONNECT_TOMBSTONE_DRIVER.to_owned(),
        native_id: Some(connector_id.to_owned()),
        strength: NativeRefStrength::Strong,
        fingerprint: None,
        ordinal: None,
        auto_review: None,
    });
    true
}

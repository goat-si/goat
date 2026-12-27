//! What a confirmed connector purge does to each line of a thread's log. Pure: no file is touched
//! here ([crate::Store::purge_connector_data] rewrites the folder with these rules).
//!
//! Every line keeps its seq and its time. Lines before the start change only where they name an
//! epoch or an engine session that the purge replaces. From the start on, everything a person did
//! not write is replaced by a tombstone.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use goat2_contracts::{
    BranchExecutionMode, HandoffLocation, HandoffTitle, NativeItemRef, NativeRefStrength,
    QuotedMessage, RequestId, UserInputQuestion,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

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
    /// The thread is a fork that still has the title made from its source's.
    pub inherited_title: bool,
    /// What [crate::Store::prepare_connector_purge] found. A purge that is cut short has already
    /// replaced some questions when it goes on, and their answers can still be to come.
    pub asked: Asked,
}

/// The questions and decisions of a purged range, as SHA-256 digests: enough to recognise an answer the
/// agent offered without keeping its words.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Asked {
    /// By the id the question had.
    questions: BTreeMap<String, AskedQuestion>,
    /// New ids of decision options, by request and old id.
    options: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AskedQuestion {
    new_id: String,
    /// The answers the agent offered. Choosing one repeats the agent's words.
    offered: BTreeSet<String>,
}

impl AskedQuestion {
    /// Whether an answer is one the agent offered, or several of them as Claude joins them.
    fn offers(&self, answer: &str) -> bool {
        let offered = |text: &str| self.offered.contains(&digest(text));
        offered(answer) || answer.split(", ").all(offered)
    }

    /// Replace every offered answer in `value`, in the shapes an answer has.
    fn remove_offered(&self, value: &mut Value) {
        match value {
            Value::String(text) if self.offers(text) => *text = gone(),
            Value::Array(items) => items.iter_mut().for_each(|item| self.remove_offered(item)),
            Value::Object(map) => map.values_mut().for_each(|item| self.remove_offered(item)),
            _ => {}
        }
    }
}

fn digest(text: &str) -> String {
    use std::fmt::Write as _;
    Sha256::digest(text.as_bytes())
        .iter()
        .fold(String::with_capacity(64), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

fn option_key(request: &RequestId, id: &str) -> String {
    digest(&format!("{}\n{id}", request.as_str()))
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
    /// Questions and decisions so far. Claude's question ids are the whole question.
    pub asked: Asked,
    /// The questions' texts, with the digest of the id each had.
    texts: Vec<(String, String)>,
}

/// How GOAT starts the message it makes of an answer given after a restart
/// (`message_answer` in goat2-host-ports). It repeats the question and its choices.
const RESTART_ANSWER: &str = "Answer to the question interrupted by restart:\n";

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
            asked: purge.asked.clone(),
            texts: Vec::new(),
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
        // Whoever sent the input, its quote repeats what another message said.
        if let LogEvent::InputAccepted(e) = event
            && let Some(quote) = &mut e.quoted_message
        {
            **quote = QuotedMessage {
                excerpt: gone(),
                message_id: None,
                selected_text: None,
                author_label: None,
                author_kind: None,
                author_bot_id: None,
                source_thread_id: None,
                source_machine_id: None,
            };
        }
        match event {
            // A thread another thread made got its title from that thread's agent.
            // An ordinary fork repeats its source's title, which can be an automatic one.
            LogEvent::ThreadCreated(e)
                if e.parent.is_some() || e.launched_by.is_some() || self.purge.inherited_title =>
            {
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
                e.trigger = None;
            }
            LogEvent::InputAccepted(e) => {
                if let Some(own) = self.own_words(&e.text) {
                    e.text = own;
                }
            }
            LogEvent::InputChanged(e)
                if e.text.is_some() && self.removed_inputs.contains(&e.input_id) =>
            {
                e.text = Some(gone());
            }
            LogEvent::ItemCompleted(e) => {
                let removed = self.purge_item(&mut e.item);
                if removed {
                    e.engine_locator = None;
                    e.blob = None;
                    e.full_item = None;
                }
            }
            LogEvent::RequestOpened(e) => {
                e.summary = gone();
                e.context = None;
                if let Some(mut questions) = e.restart_questions.take() {
                    self.purge_questions(&mut questions);
                }
                e.code_cell_approval = None;
                for (n, option) in e.options.iter_mut().flatten().enumerate() {
                    let new_id = format!("option-{}", n + 1);
                    if e.recommended.as_ref() == Some(&option.id) {
                        e.recommended = Some(new_id.clone());
                    }
                    let old = std::mem::replace(&mut option.id, new_id.clone());
                    let key = option_key(&e.request_id, &old);
                    self.asked.options.entry(key).or_insert(new_id);
                    option.label = gone();
                    option.consequence = gone();
                }
                if let Some(item) = e.item.as_mut() {
                    self.purge_item(item);
                }
                if let Some(secret) = e.secret.as_mut() {
                    secret.label = gone();
                    secret.reason = gone();
                    secret.placeholder = None;
                    secret.site_origin = None;
                }
                if let Some(handoff) = e.handoff.as_mut()
                    && let (Ok(title), Ok(location)) = (
                        HandoffTitle::parse(&gone()),
                        HandoffLocation::parse(&gone()),
                    )
                {
                    handoff.title = title;
                    handoff.location = location;
                }
            }
            LogEvent::RequestResolved(e) => {
                if let Some(id) = e.option_id.as_mut()
                    && let Some(new) = self.asked.options.get(&option_key(&e.request_id, id))
                {
                    id.clone_from(new);
                }
                if let Some(answers) = e.answers.take() {
                    e.answers = Some(self.purge_answers(answers));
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

impl Rules<'_> {
    /// The answers under the questions' new ids. A chosen answer goes, since its words are the agent's.
    /// What the person typed stays.
    fn purge_answers(&self, answers: Map<String, Value>) -> Map<String, Value> {
        answers
            .into_iter()
            .enumerate()
            .map(|(n, (id, mut answer))| {
                let Some(asked) = self.asked.questions.get(&digest(&id)) else {
                    return (format!("question-{}", n + 1), answer);
                };
                asked.remove_offered(&mut answer);
                (asked.new_id.clone(), answer)
            })
            .collect()
    }

    /// What the person said in a message GOAT made of their answer after a restart. None for any other
    /// text. When the question is no longer known, the answer itself still is on its own line.
    fn own_words(&self, text: &str) -> Option<String> {
        let made = text.strip_prefix(RESTART_ANSWER)?;
        let Some((_, answers)) = made.split_once("\n\nAnswers:") else {
            return Some(gone());
        };
        let mut kept = Vec::new();
        for (id, text) in &self.texts {
            if let Some((_, answer)) = answers.split_once(&format!("\n- {text}: ")) {
                // Up to the next question or the note.
                let end = self
                    .texts
                    .iter()
                    .map(|(_, next)| format!("\n- {next}: "))
                    .chain(["\n- note: ".to_owned()])
                    .filter_map(|next| answer.find(&next))
                    .min()
                    .unwrap_or(answer.len());
                let answer = &answer[..end];
                let offered = self
                    .asked
                    .questions
                    .get(id)
                    .is_none_or(|asked| asked.offers(answer));
                if !offered && answer != "(no answer)" {
                    kept.push(answer.to_owned());
                }
            }
        }
        if let Some((_, note)) = answers.split_once("\n- note: ") {
            kept.push(note.to_owned());
        }
        kept.sort();
        Some(if kept.is_empty() {
            gone()
        } else {
            kept.join("\n")
        })
    }

    fn purge_questions(&mut self, questions: &mut [UserInputQuestion]) {
        for (n, question) in questions.iter_mut().enumerate() {
            let new_id = format!("question-{}", n + 1);
            let old_id = std::mem::replace(&mut question.id, new_id.clone());
            let old_id = digest(&old_id);
            self.texts.push((old_id.clone(), question.question.clone()));
            let offered: Vec<String> = question
                .options
                .iter()
                .flat_map(|option| [Some(&option.label), option.value.as_ref()])
                .flatten()
                .map(|text| digest(text))
                .collect();
            self.asked
                .questions
                .entry(old_id)
                .or_insert_with(|| AskedQuestion {
                    new_id,
                    offered: BTreeSet::new(),
                })
                // An agent can use one id for several questions.
                .offered
                .extend(offered);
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
    fn purge_item(&mut self, item: &mut TurnItem) -> bool {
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
                    // Rewritten: a blob with the text as it was goes too.
                    let own = self.own_words(text);
                    let rewritten = own.is_some();
                    if let Some(own) = own {
                        *text = own;
                    }
                    return rewritten;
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
            TurnItemBody::UserInputRequest { questions, .. } => self.purge_questions(questions),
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
                workflow,
                ..
            } => {
                *prompt = gone();
                *progress = None;
                *result = Some(gone());
                *workflow = None;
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
            native_id: Some(self.purge.connector_id.clone()),
            strength: NativeRefStrength::Strong,
            fingerprint: None,
            ordinal: None,
            auto_review: None,
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A purge that stopped after the file with the questions goes on with the file that has the answers.
    #[test]
    fn answers_in_a_later_file_are_recognised_after_a_crash() {
        let mut purge = ConnectorPurge {
            connector_id: "gmail".into(),
            start_seq: Some(1),
            cutoff_seq: 9,
            new_epoch: Epoch::new("new"),
            epochs: BTreeMap::new(),
            engine_sessions: BTreeSet::new(),
            inherited_title: false,
            asked: Asked::default(),
        };
        let event = |value| -> LogEvent { serde_json::from_value(value).unwrap() };
        let mut asked = event(json!({"type": "item.completed", "runId": "r", "item": {
            "id": "ask", "threadId": "t", "ordinal": 1, "status": "completed",
            "updatedAt": "2026-12-23T00:00:00Z", "type": "user_input_request", "requestId": "q",
            "questions": [{"id": "CANARY?", "header": "h", "question": "CANARY?", "options": [
                {"label": "CANARY one", "description": "d"},
                {"label": "CANARY two", "description": "d"}]}]}}));
        let mut decide = event(
            json!({"type": "request.opened", "requestId": "d", "runId": "r",
            "kind": "decision", "summary": "s",
            "options": [{"id": "CANARY", "label": "l", "consequence": "c"}]}),
        );
        let mut before = Rules::new(&purge);
        before.apply(1, &mut asked);
        before.apply(2, &mut decide);
        let kept = serde_json::to_string(&before.asked).unwrap();
        assert!(!kept.contains("CANARY"), "{kept}");
        purge.asked = serde_json::from_str(&kept).unwrap();

        let mut after = Rules::new(&purge);
        // The first file again, as the first pass left it.
        after.apply(1, &mut asked);
        after.apply(2, &mut decide);
        for answer in [
            json!("CANARY one"),
            json!("CANARY one, CANARY two"),
            json!(["CANARY two", "typed"]),
            json!({"answers": ["CANARY one", "typed"]}),
        ] {
            let typed = answer.to_string().contains("typed");
            let mut line = event(json!({"type": "request.resolved", "requestId": "q",
                "outcome": "answered", "answers": {"CANARY?": answer}}));
            after.apply(3, &mut line);
            let line = serde_json::to_string(&line).unwrap();
            assert!(
                !line.contains("CANARY") && line.contains("question-1"),
                "{line}"
            );
            assert_eq!(line.contains("typed"), typed, "{line}");
        }
        let mut line = event(json!({"type": "request.resolved", "requestId": "d",
            "outcome": "decided", "optionId": "CANARY"}));
        after.apply(4, &mut line);
        assert!(!serde_json::to_string(&line).unwrap().contains("CANARY"));
    }

    #[test]
    fn two_questions_with_one_id_both_lose_the_offered_answers() {
        let purge = ConnectorPurge {
            connector_id: "gmail".into(),
            start_seq: Some(1),
            cutoff_seq: 9,
            new_epoch: Epoch::new("new"),
            epochs: BTreeMap::new(),
            engine_sessions: BTreeSet::new(),
            inherited_title: false,
            asked: Asked::default(),
        };
        let mut rules = Rules::new(&purge);
        for (seq, offered) in [(1, "CANARY first"), (3, "CANARY second")] {
            let mut asked: LogEvent = serde_json::from_value(json!({"type": "item.completed",
                "runId": "r", "item": {"id": "ask", "threadId": "t", "ordinal": 1,
                "status": "completed", "updatedAt": "2026-12-23T00:00:00Z",
                "type": "user_input_request", "requestId": "q", "questions": [{"id": "choice",
                "header": "h", "question": "Which?", "options": [
                {"label": offered, "description": "d"}]}]}}))
            .unwrap();
            rules.apply(seq, &mut asked);
            let mut answered: LogEvent = serde_json::from_value(json!({"type": "request.resolved",
                "requestId": "q", "outcome": "answered", "answers": {"choice": offered}}))
            .unwrap();
            rules.apply(seq + 1, &mut answered);
            let line = serde_json::to_string(&answered).unwrap();
            assert!(!line.contains("CANARY"), "{line}");
        }
    }
}

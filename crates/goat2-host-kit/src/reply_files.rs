//! Files an agent attached to its own reply (MCP "attachment.deliver").
//!
//! The files belong to the run's final message, which is only known to be final when the run ends:
//! the host holds back the latest message that may be the answer until the engine does something
//! else (then it was a note on the way, stored without the files) or the run ends (then it carries
//! them). One message holds both, so a client that folds everything before a run's last message
//! never folds the answer away behind its own files.

use goat2_contracts::{
    AssistantMessagePhase, ChatAttachment, ItemCompleted, ItemId, MessageId, RunId, ThreadId,
    TurnItem, TurnItemBody, TurnItemStatus,
};

/// Most files one reply carries.
pub const REPLY_FILES_MAX: usize = 32;

/// The files waiting for one run's answer. They never join another run: files of a run that ended
/// without taking them (a start that was declined, a log that failed) are dropped.
#[derive(Debug, Clone, Default)]
pub struct ReplyFiles {
    run: Option<RunId>,
    files: Vec<ChatAttachment>,
}

impl ReplyFiles {
    pub fn count(&self, run: &RunId) -> usize {
        if self.run.as_ref() == Some(run) {
            self.files.len()
        } else {
            0
        }
    }

    pub fn add(&mut self, run: &RunId, files: Vec<ChatAttachment>) {
        if self.run.as_ref() != Some(run) {
            self.files.clear();
            self.run = Some(run.clone());
        }
        self.files.extend(files);
    }

    pub fn take(&mut self, run: &RunId) -> Vec<ChatAttachment> {
        let waiting = std::mem::take(self);
        if waiting.run.as_ref() == Some(run) {
            waiting.files
        } else {
            Vec::new()
        }
    }
}

/// Whether this finished item may be the run's answer to the person, so the files can go with it.
/// A note between tool calls, a partial answer, and a message that is never shown (NO_REPLY) cannot.
pub fn may_carry_files(item: &TurnItem) -> bool {
    matches!(&item.body, TurnItemBody::AssistantMessage { phase, text, streaming: false, .. }
        if !matches!(phase, Some(AssistantMessagePhase::Commentary | AssistantMessagePhase::PartialAnswer))
            && !text.trim().is_empty()
            && !crate::push::silence::is_no_reply_placeholder(text))
}

/// The run's last line with its files: the held answer, or a message of files alone when the run
/// ended without one. None when there is nothing to store.
pub fn finish(
    held: Option<ItemCompleted>,
    files: Vec<ChatAttachment>,
    thread_id: &ThreadId,
    run_id: &RunId,
    turn_id: &str,
    now: &str,
) -> Option<ItemCompleted> {
    if files.is_empty() {
        return held;
    }
    let mut line = held.unwrap_or_else(|| {
        let id = format!("reply-files:{run_id}");
        let item = TurnItem {
            id: ItemId::new(id.as_str()),
            thread_id: thread_id.clone(),
            run_id: Some(run_id.clone()),
            provider_thread_id: None,
            provider_turn_id: (!turn_id.is_empty()).then(|| turn_id.to_owned()),
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: TurnItemStatus::Completed,
            title: None,
            started_at: Some(now.to_owned()),
            completed_at: Some(now.to_owned()),
            updated_at: now.to_owned(),
            body: TurnItemBody::AssistantMessage {
                phase: Some(AssistantMessagePhase::FinalAnswer),
                delivery: None,
                message_id: MessageId::new(id.as_str()),
                text: String::new(),
                attachments: None,
                streaming: false,
            },
        };
        ItemCompleted::new(run_id.clone(), item, None)
    });
    if let TurnItemBody::AssistantMessage { attachments, .. } = &mut line.item.body {
        attachments.get_or_insert_default().extend(files);
    }
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(phase: Option<AssistantMessagePhase>, text: &str) -> TurnItem {
        let file = finish(
            None,
            vec![file("a.pdf")],
            &"t".into(),
            &"r".into(),
            "",
            "now",
        );
        let mut item = file.expect("a files message").item;
        item.body = TurnItemBody::AssistantMessage {
            phase,
            delivery: None,
            message_id: MessageId::new("m"),
            text: text.into(),
            attachments: None,
            streaming: false,
        };
        item
    }

    fn file(name: &str) -> ChatAttachment {
        serde_json::from_value(serde_json::json!({
            "type": "file", "id": format!("att_{name}"), "name": name,
            "mimeType": "application/octet-stream", "sizeBytes": 1
        }))
        .expect("an attachment")
    }

    #[test]
    fn only_a_shown_answer_may_carry_files() {
        assert!(may_carry_files(&message(None, "Done.")));
        assert!(may_carry_files(&message(
            Some(AssistantMessagePhase::FinalAnswer),
            "Done."
        )));
        for (phase, text) in [
            (Some(AssistantMessagePhase::Commentary), "Working."),
            (Some(AssistantMessagePhase::PartialAnswer), "Half"),
            (None, "  "),
            (None, "NO_REPLY"),
        ] {
            assert!(!may_carry_files(&message(phase, text)), "{text}");
        }
    }

    #[test]
    fn files_of_a_run_that_never_answered_do_not_join_the_next() {
        let (a, b) = (RunId::from("a"), RunId::from("b"));
        let mut waiting = ReplyFiles::default();
        waiting.add(&a, vec![file("payroll.xlsx")]);
        assert_eq!((waiting.count(&a), waiting.count(&b)), (1, 0));
        assert_eq!(waiting.take(&b), vec![]);
        waiting.add(&a, vec![file("payroll.xlsx")]);
        waiting.add(&b, vec![file("b.pdf")]);
        assert_eq!(waiting.take(&b), vec![file("b.pdf")]);
        assert_eq!(waiting.count(&b), 0);
    }

    #[test]
    fn a_run_without_files_stores_its_answer_unchanged_and_no_extra_message() {
        let held = ItemCompleted::new("r".into(), message(None, "Done."), None);
        let same = finish(
            Some(held.clone()),
            vec![],
            &"t".into(),
            &"r".into(),
            "",
            "now",
        );
        assert_eq!(same, Some(held));
        assert_eq!(
            finish(None, vec![], &"t".into(), &"r".into(), "", "now"),
            None
        );
    }
}

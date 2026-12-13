//! Engine-only prompts for side chats; pure rendering and parent-reading live in
//! `goat2_host_ports::core::side_chat`.

#[cfg(test)]
mod tests;

use std::sync::Arc;

use goat2_contracts::{ContentStreamKind, QueuedInput, ThreadId};
use goat2_host_ports::core::side_chat::{
    LiveAnswer, MAX_MESSAGE_CHARS, MAX_MESSAGES, build_side_chat_engine_inputs, clip,
};

#[cfg(test)]
use goat2_contracts::{
    Fold, InputId, InputSource, LogEvent, RequestKind, RunOutcome, ThreadCard, text::utf16_len,
};
#[cfg(test)]
use goat2_host_ports::core::side_chat::{
    MAX_TRANSCRIPT_CHARS, Message, SIDE_CHAT_NOTE, STILL_WRITING, TRUNCATED, UNREADABLE_PARENT,
    parent_context, read_parent, run_status,
};

use super::Host;
use crate::engine::EngineInput;
use crate::store::ThreadStore;

/// The parent's unfinished assistant answers, newest last (at most [MAX_MESSAGES]).
pub(super) fn live_answers(host: &Host, parent: &ThreadId) -> Vec<LiveAnswer> {
    let live = host.inner.live.lock().expect("live");
    let Some(entry) = live.get(parent) else {
        return Vec::new();
    };
    let answers: Vec<_> = entry
        .streaming
        .iter()
        .filter(|s| s.kind == ContentStreamKind::AssistantText)
        .collect();
    answers[answers.len().saturating_sub(MAX_MESSAGES)..]
        .iter()
        .map(|s| LiveAnswer {
            item_id: s.item_id.clone(),
            after_seq: s.after_seq,
            at: s.at.clone(),
            text: clip(&s.text, MAX_MESSAGE_CHARS),
        })
        .collect()
}

pub(super) async fn engine_inputs(
    store: &Arc<dyn ThreadStore>,
    parent: Option<&ThreadId>,
    inputs: &[QueuedInput],
    live: impl FnOnce(&ThreadId) -> Vec<LiveAnswer> + Send,
) -> Vec<EngineInput> {
    build_side_chat_engine_inputs(
        store,
        parent,
        inputs,
        live,
        super::actor::is_native_skill_author,
    )
    .await
}

#[cfg(test)]
pub(super) fn queued_engine_input(input: &QueuedInput, prefix: &str) -> EngineInput {
    goat2_host_ports::core::side_chat::queued_engine_input(
        input,
        prefix,
        super::actor::is_native_skill_author(input),
    )
}

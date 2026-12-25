//! The title of a chat that gets its first message.

use goat2_contracts::{
    RequestId, ThreadCard, ThreadChanged, ThreadKind, TitleRegeneration, TitleSource,
};
use goat2_host_kit::title_prompt::title_set_before_first_message;

/// Whether a person's message on this card may be its first one (v1 `getMessageCount === 0`):
/// no input, run or engine session yet. A card cached before lane A folded `lastActivityAt` has
/// it absent; such a thread has an engine ref once it ran, so it is never taken for a new one.
pub fn never_used(card: &ThreadCard) -> bool {
    card.last_activity_at.is_none()
        && card.active_run_id.is_none()
        && card.latest_run_completed_at.is_none()
        && card.engine_ref.is_none()
}

/// Part 4 P4-D: the automatic title the trivial guard took from a greeting ("hi"); the thread's
/// first message with a task replaces it with the model's title, once.
pub fn trivial_seed(card: &ThreadCard) -> bool {
    card.title_source == Some(TitleSource::Auto) && card.last_title_regeneration.is_none()
}

/// v1 `thread.message.send` (Orchestrator.ts:5277-5310): a person's first message records a
/// pending title request in the same commit as the message, unless the title was set on purpose
/// ([title_set_before_first_message]) or a request is already pending. Bot threads keep their
/// bot's name. The caller writes the returned change in the message's own append, so a crash
/// keeps both or neither (a pending request found at restart is settled by the store).
/// Part 4 P4-D: a trivial first message ([goat2_host_kit::title_prompt::trivial_first_message])
/// starts no model call: the change sets the message itself as an automatic title, which a later
/// message with a task still replaces ([trivial_seed]).
pub fn initial_title_request(
    card: &ThreadCard,
    accepted: &goat2_contracts::InputAccepted,
    request_id: &RequestId,
    now: &str,
) -> Option<ThreadChanged> {
    let summary = goat2_host_kit::media_turn::input_summary(accepted);
    let first_message = summary.as_str();
    let trivial = accepted.attachments.is_empty()
        && goat2_host_kit::title_prompt::trivial_first_message(first_message);
    let by_person = card.title_source == Some(TitleSource::Person);
    // A media-only message's seed names its files, which its summary does not repeat word for word.
    let media_seed = !by_person
        && goat2_host_kit::media_turn::is_media_title_seed(
            &card.title,
            &accepted.text,
            &accepted.attachments,
        );
    let wanted = card.kind != ThreadKind::Bot
        && card.title_regeneration.is_none()
        && !first_message.trim().is_empty()
        && ((trivial_seed(card) && !trivial)
            || (never_used(card)
                && (media_seed
                    || !title_set_before_first_message(
                        &card.title,
                        first_message,
                        card.side_chat_of.is_some(),
                        by_person,
                    ))));
    if wanted && trivial {
        return Some(ThreadChanged {
            title: Some(
                first_message
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            title_source: Some(Some(TitleSource::Auto)),
            ..Default::default()
        });
    }
    wanted.then(|| ThreadChanged {
        title_regeneration: Some(TitleRegeneration {
            request_id: request_id.clone(),
            started_at: now.to_owned(),
        }),
        ..Default::default()
    })
}

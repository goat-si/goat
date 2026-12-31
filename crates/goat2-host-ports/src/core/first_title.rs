//! The title of a chat that gets its first message.

use goat2_contracts::{
    InputSource, RequestId, ThreadCard, ThreadChanged, ThreadKind, TitleRegeneration, TitleSource,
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

/// A greeting or a bot's default name left in place by a routine. The first
/// substantive message replaces it once.
pub fn trivial_seed(card: &ThreadCard) -> bool {
    card.title_source == Some(TitleSource::Auto) && card.last_title_regeneration.is_none()
}

/// Committed with the first message under the thread's write lock. A greeting
/// needs no model call and leaves a [trivial_seed] for the first task.
pub fn initial_title_request(
    card: &ThreadCard,
    accepted: &goat2_contracts::InputAccepted,
    request_id: &RequestId,
    now: &str,
) -> Option<ThreadChanged> {
    if card.title_regeneration.is_some() {
        return None;
    }
    let bot = card.kind == ThreadKind::Bot;
    if bot && accepted.from == InputSource::System {
        // Mark the default as automatic in the same append, without titling a routine's text.
        return (never_used(card) && card.title_source.is_none()).then(|| ThreadChanged {
            title_source: Some(Some(TitleSource::Auto)),
            ..Default::default()
        });
    }
    let first_message = goat2_host_kit::media_turn::input_summary(accepted);
    if first_message.trim().is_empty() {
        return None;
    }
    let trivial = accepted.attachments.is_empty()
        && goat2_host_kit::title_prompt::trivial_first_message(&first_message);
    let by_person = card.title_source == Some(TitleSource::Person);
    // A bot name is a seed. Even an identical explicit tab name has a source.
    let seed = if bot {
        card.title_source.is_none()
    } else {
        (!by_person
            && goat2_host_kit::media_turn::is_media_title_seed(
                &card.title,
                &accepted.text,
                &accepted.attachments,
            ))
            || !title_set_before_first_message(
                &card.title,
                &first_message,
                card.side_chat_of.is_some(),
                by_person,
            )
    };
    let wanted = (never_used(card) && seed) || (trivial_seed(card) && !trivial);
    if !wanted {
        return None;
    }
    if trivial {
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
    Some(ThreadChanged {
        title_regeneration: Some(TitleRegeneration {
            request_id: request_id.clone(),
            started_at: now.to_owned(),
        }),
        ..Default::default()
    })
}

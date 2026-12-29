//! Which side chat "Open side chat" goes back to, for Swift and Kotlin (goat2_client_core::domains::side_chats).
//! Synchronous and panic-contained: a failure reads as "no side chat".

use std::panic::{AssertUnwindSafe, catch_unwind};

use goat2_client_core::domains::side_chats as core;

/// A thread card. `machine` is the machine that owns the thread, by the same name on every card.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSideChatCard {
    pub id: String,
    pub machine: String,
    pub side_chat_of: Option<String>,
    pub is_archived: bool,
    pub has_conversation: bool,
    pub created_ms: Option<i64>,
}

/// The side chat opened last on this device. `had_card` is false only for a new one whose card is on the way.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLastSideChat {
    pub id: String,
    pub had_card: bool,
}

/// The id of the side chat to go back to. None when the client has to start one.
#[uniffi::export]
pub fn resume_side_chat(
    parent_id: String,
    machine: String,
    cards: Vec<FfiSideChatCard>,
    last: Option<FfiLastSideChat>,
) -> Option<String> {
    catch_unwind(AssertUnwindSafe(|| {
        let cards: Vec<_> = cards
            .into_iter()
            .map(|card| core::SideChatCard {
                id: card.id,
                machine: card.machine,
                side_chat_of: card.side_chat_of,
                is_archived: card.is_archived,
                has_conversation: card.has_conversation,
                created_ms: card.created_ms,
            })
            .collect();
        let last = last.map(|last| core::LastSideChat {
            id: last.id,
            had_card: last.had_card,
        });
        core::resume_side_chat(&parent_id, &machine, &cards, last.as_ref())
    }))
    .unwrap_or(None)
}

/// `projectPage` for one page of the threads under a main thread, with its side chats.
#[uniffi::export]
pub fn side_chat_page_json(
    parent_id: String,
    node_id: Option<String>,
    before: Option<String>,
) -> String {
    core::side_chat_page_request(&parent_id, node_id.as_deref(), before.as_deref()).to_string()
}

/// Whether a refused side chat page says that nothing is under the thread.
#[uniffi::export]
pub fn is_empty_side_chat_page(error_message: String) -> bool {
    core::is_empty_side_chat_page(&error_message)
}

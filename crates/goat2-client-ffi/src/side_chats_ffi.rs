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
    pub state: FfiSideChatState,
    /// Its last activity.
    pub updated_ms: Option<i64>,
}

/// What the person wants to know of a side chat, from the least to the most urgent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSideChatState {
    Idle,
    NewAnswer,
    Failed,
    Working,
    NeedsYou,
}

impl From<FfiSideChatState> for core::SideChatState {
    fn from(state: FfiSideChatState) -> Self {
        match state {
            FfiSideChatState::Idle => Self::Idle,
            FfiSideChatState::NewAnswer => Self::NewAnswer,
            FfiSideChatState::Failed => Self::Failed,
            FfiSideChatState::Working => Self::Working,
            FfiSideChatState::NeedsYou => Self::NeedsYou,
        }
    }
}

impl From<core::SideChatState> for FfiSideChatState {
    fn from(state: core::SideChatState) -> Self {
        match state {
            core::SideChatState::Idle => Self::Idle,
            core::SideChatState::NewAnswer => Self::NewAnswer,
            core::SideChatState::Failed => Self::Failed,
            core::SideChatState::Working => Self::Working,
            core::SideChatState::NeedsYou => Self::NeedsYou,
        }
    }
}

impl From<FfiSideChatCard> for core::SideChatCard {
    fn from(card: FfiSideChatCard) -> Self {
        Self {
            id: card.id,
            machine: card.machine,
            side_chat_of: card.side_chat_of,
            is_archived: card.is_archived,
            has_conversation: card.has_conversation,
            created_ms: card.created_ms,
            state: card.state.into(),
            updated_ms: card.updated_ms,
        }
    }
}

/// The side chats a main thread shows. `ids` is never empty, the latest activity first. `state` is the most urgent one.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiShownSideChats {
    pub ids: Vec<String>,
    pub state: FfiSideChatState,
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
        let cards: Vec<_> = cards.into_iter().map(Into::into).collect();
        let last = last.map(|last| core::LastSideChat {
            id: last.id,
            had_card: last.had_card,
        });
        core::resume_side_chat(&parent_id, &machine, &cards, last.as_ref())
    }))
    .unwrap_or(None)
}

/// The side chats the main thread shows. None without one.
#[uniffi::export]
pub fn shown_side_chats(
    parent_id: String,
    machine: String,
    cards: Vec<FfiSideChatCard>,
    last_id: Option<String>,
) -> Option<FfiShownSideChats> {
    catch_unwind(AssertUnwindSafe(|| {
        let cards: Vec<_> = cards.into_iter().map(Into::into).collect();
        core::shown_side_chats(&parent_id, &machine, &cards, last_id.as_deref()).map(|shown| {
            FfiShownSideChats {
                ids: shown.ids,
                state: shown.state.into(),
            }
        })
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

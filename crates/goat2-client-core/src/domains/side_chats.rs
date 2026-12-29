//! Which side chat of a main thread "Open side chat" goes back to. Both phone apps ask this, so leaving a side chat and
//! coming back never starts a new one while an old one is open.
//!
//! A host with `zero_idle_bootstrap/1` leaves idle side chats out of its first answer. There the client reads the thread's
//! group ([`side_chat_page_request`]) before it decides. A card that is only missing on the phone proves nothing.

use serde_json::{Value, json};

use super::thread_groups::{FILL_PAGE_SIZE, GroupPageFilter, group_page_request};

/// A side chat card as a client holds it. Machines are compared as given, so the caller passes one name per machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideChatCard {
    /// The thread's own id, without a machine in it.
    pub id: String,
    /// The machine that owns the thread.
    pub machine: String,
    /// The main thread's own id. None or blank for a thread that is no side chat.
    pub side_chat_of: Option<String>,
    pub is_archived: bool,
    /// A question, an answer or a run. False for a side chat that was only opened.
    pub has_conversation: bool,
    pub created_ms: Option<i64>,
    pub state: SideChatState,
    /// Its last activity.
    pub updated_ms: Option<i64>,
}

/// What the person wants to know of a side chat, from the least to the most urgent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum SideChatState {
    #[default]
    Idle,
    /// An answer nobody has read.
    NewAnswer,
    Failed,
    Working,
    /// It waits for an approval or an answer.
    NeedsYou,
}

/// The side chats a main thread shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownSideChats {
    /// Never empty, the latest activity first.
    pub ids: Vec<String>,
    /// The most urgent one of them all.
    pub state: SideChatState,
}

/// The side chat of this main thread that the person opened last on this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastSideChat {
    pub id: String,
    /// Its card would be among the given ones if it were still open. False only for a new one whose card is on the way.
    pub had_card: bool,
}

/// Whether a refused [`side_chat_page_request`] says that nothing is under the thread. The host has no code for it.
pub fn is_empty_side_chat_page(error_message: &str) -> bool {
    error_message.trim() == "there is no such group"
}

/// `projectPage` for one page of the threads under a main thread. The side chats are among them. `node_id` only names a
/// linked machine.
pub fn side_chat_page_request(
    parent_id: &str,
    node_id: Option<&str>,
    before: Option<&str>,
) -> Value {
    let key = format!("thread:{}", parent_id.trim());
    let mut page = group_page_request(&key, node_id, GroupPageFilter::All, before);
    page["limit"] = json!(FILL_PAGE_SIZE);
    page
}

/// The side chats the main thread shows, or None without one. Side chats that were only opened stay out as long as there is
/// another one, except the one opened last: that is where "Open side chat" leads. Of several empty ones the newest shows.
pub fn shown_side_chats(
    parent_id: &str,
    machine: &str,
    cards: &[SideChatCard],
    last_id: Option<&str>,
) -> Option<ShownSideChats> {
    let parent_id = parent_id.trim();
    if parent_id.is_empty() {
        return None;
    }
    let mut open: Vec<&SideChatCard> = cards
        .iter()
        .filter(|card| is_open_side_chat(card, parent_id, machine))
        .collect();
    open.sort_by_key(|card| {
        std::cmp::Reverse((
            card.updated_ms.max(card.created_ms),
            card.created_ms,
            card.id.as_str(),
        ))
    });
    let is_used = |card: &SideChatCard| {
        card.has_conversation
            || card.state != SideChatState::Idle
            || last_id == Some(card.id.as_str())
    };
    if open.iter().any(|card| is_used(card)) {
        open.retain(|card| is_used(card));
    } else {
        open.truncate(1);
    }
    let state = open.iter().map(|card| card.state).max()?;
    Some(ShownSideChats {
        ids: open.into_iter().map(|card| card.id.clone()).collect(),
        state,
    })
}

fn is_open_side_chat(card: &SideChatCard, parent_id: &str, machine: &str) -> bool {
    !card.is_archived
        && card.machine == machine
        && card.side_chat_of.as_deref().map(str::trim) == Some(parent_id)
}

fn is_archived_side_chat(card: &SideChatCard, parent_id: &str, machine: &str) -> bool {
    card.is_archived
        && card.machine == machine
        && card.side_chat_of.as_deref().map(str::trim) == Some(parent_id)
}

/// Archived side chats of a main thread, newest activity first, for the reversible "Archived side chats"
/// disclosure in mobile Side Chats sheets (1:1 mirrored in Swift & Kotlin until the next UniFFI refresh).
pub fn archived_side_chats(parent_id: &str, machine: &str, cards: &[SideChatCard]) -> Vec<String> {
    let parent_id = parent_id.trim();
    if parent_id.is_empty() {
        return Vec::new();
    }
    let mut archived: Vec<&SideChatCard> = cards
        .iter()
        .filter(|card| is_archived_side_chat(card, parent_id, machine))
        .collect();
    archived.sort_by_key(|card| {
        std::cmp::Reverse((
            card.updated_ms.max(card.created_ms),
            card.created_ms,
            card.id.as_str(),
        ))
    });
    archived.into_iter().map(|card| card.id.clone()).collect()
}

/// The side chat to go back to: the one opened last, else the newest with a conversation, else the newest. None when the
/// main thread has no open side chat, and then the client starts one.
pub fn resume_side_chat(
    parent_id: &str,
    machine: &str,
    cards: &[SideChatCard],
    last: Option<&LastSideChat>,
) -> Option<String> {
    let parent_id = parent_id.trim();
    if parent_id.is_empty() {
        return None;
    }
    let own = |card: &&SideChatCard| {
        card.machine == machine && card.side_chat_of.as_deref().map(str::trim) == Some(parent_id)
    };
    if let Some(last) = last {
        match cards.iter().filter(own).find(|card| card.id == last.id) {
            Some(card) if !card.is_archived => return Some(card.id.clone()),
            None if !last.had_card => return Some(last.id.clone()),
            _ => {}
        }
    }
    cards
        .iter()
        .filter(own)
        .filter(|card| !card.is_archived)
        .max_by_key(|card| (card.has_conversation, card.created_ms, card.id.as_str()))
        .map(|card| card.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(
        id: &str,
        machine: &str,
        parent: Option<&str>,
        is_archived: bool,
        created_ms: Option<i64>,
        updated_ms: Option<i64>,
    ) -> SideChatCard {
        SideChatCard {
            id: id.to_string(),
            machine: machine.to_string(),
            side_chat_of: parent.map(str::to_string),
            is_archived,
            has_conversation: true,
            created_ms,
            state: SideChatState::Idle,
            updated_ms,
        }
    }

    #[test]
    fn archived_side_chats_filters_and_sorts_newest_first() {
        let cards = vec![
            card("open-1", "mac", Some("p1"), false, Some(100), Some(500)),
            card("arch-old", "mac", Some("p1"), true, Some(100), Some(200)),
            card("arch-new", "mac", Some("p1"), true, Some(150), Some(400)),
            card("arch-tie-a", "mac", Some("p1"), true, Some(300), None),
            card("arch-tie-b", "mac", Some("p1"), true, Some(300), None),
            card(
                "arch-other-machine",
                "linux",
                Some("p1"),
                true,
                Some(900),
                Some(900),
            ),
            card(
                "arch-other-parent",
                "mac",
                Some("p2"),
                true,
                Some(900),
                Some(900),
            ),
            card("arch-no-parent", "mac", None, true, Some(900), Some(900)),
        ];
        assert_eq!(
            archived_side_chats("p1", "mac", &cards),
            vec!["arch-new", "arch-tie-b", "arch-tie-a", "arch-old"]
        );
        assert!(archived_side_chats("  ", "mac", &cards).is_empty());
    }
}

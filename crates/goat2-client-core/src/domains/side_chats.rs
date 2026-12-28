//! Which side chat of a main thread "Open side chat" goes back to. Both phone apps ask this, so leaving a side chat and
//! coming back never starts a new one while an old one is open.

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
}

/// The side chat of this main thread that the person opened last on this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastSideChat {
    pub id: String,
    /// Its card was here before. Without one now, the side chat is archived or deleted. A new one has no card yet.
    pub had_card: bool,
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

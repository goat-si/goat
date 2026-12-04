//! What the inbox feed publishes (moved from goat2-host `core/inbox_feed.rs`, PART_HOT Wave 2 W2-ports):
//! the WebSocket router and `WsHost` name these types; the feed itself stays in core.

use std::sync::Arc;

use goat2_contracts::{DecisionItem, ThreadId};

/// One published inbox: the open items, newest first, as [crate::bot::decisions::inbox] orders
/// them, and the threads whose items it leaves out because they could not be read (C5-31),
/// computed once per published list for every subscription.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InboxList {
    pub items: Vec<DecisionItem>,
    pub unreadable: Option<goat2_contracts::InboxUnreadable>,
}

impl std::ops::Deref for InboxList {
    type Target = Vec<DecisionItem>;
    fn deref(&self) -> &Vec<DecisionItem> {
        &self.items
    }
}

/// A list with every thread read.
impl From<Vec<DecisionItem>> for InboxList {
    fn from(items: Vec<DecisionItem>) -> Self {
        Self {
            items,
            unreadable: None,
        }
    }
}

impl PartialEq<Vec<DecisionItem>> for InboxList {
    fn eq(&self, items: &Vec<DecisionItem>) -> bool {
        self.unreadable.is_none() && self.items == *items
    }
}

/// C5-31's `unreadable` for these damaged threads: sorted, each once, the first
/// [goat2_contracts::limits::INBOX_UNREADABLE_IDS_MAX] of them and how many there are; None for
/// none.
pub fn unreadable_of(mut threads: Vec<ThreadId>) -> Option<goat2_contracts::InboxUnreadable> {
    threads.sort_unstable();
    threads.dedup();
    if threads.is_empty() {
        return None;
    }
    let total = u32::try_from(threads.len()).unwrap_or(u32::MAX);
    threads.truncate(goat2_contracts::limits::INBOX_UNREADABLE_IDS_MAX);
    Some(goat2_contracts::InboxUnreadable {
        thread_ids: threads,
        total,
    })
}

/// A published list, shared by every subscription.
pub type InboxItems = Arc<InboxList>;

/// Why the feed has no list: its last read failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InboxReadFailed {
    #[error(transparent)]
    Read(#[from] crate::bot::decisions::InboxError),
    #[error("the inbox could not be read")]
    Failed,
}

/// What the feed publishes: the open items, or why the last read failed.
pub type InboxState = Result<InboxItems, InboxReadFailed>;

//! Where a stream belongs: the thread or GOAT Bot scope a client holds, and the item a change names.
//!
//! Every type is owned, flat data (strings, integers, options and enums), so a UniFFI wrapper can
//! expose it as a record or enum unchanged.

/// One thread as a client holds it. `account_generation` changes when the signed-in account changes,
/// so state held for an older account never mixes with the new one; `machine_id` is the remote
/// machine's node id, `None` for a thread on the connected host itself.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ThreadKey {
    pub account_generation: u64,
    pub environment_id: String,
    pub machine_id: Option<String>,
    pub thread_id: String,
}

/// A set of streams a client holds together.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StreamScope {
    /// One thread: frames for any other thread id are ignored (`frame.threadId !== state.threadId`).
    Thread { key: ThreadKey },
    /// A GOAT Bot conversation: it streams items from any of the bot's source threads, each held on
    /// its own.
    GoatBot {
        account_generation: u64,
        environment_id: String,
        machine_id: Option<String>,
        bot_id: String,
    },
}

impl StreamScope {
    /// The scope of one thread.
    pub fn thread(key: ThreadKey) -> Self {
        Self::Thread { key }
    }

    /// The account generation the scope was opened under.
    pub fn account_generation(&self) -> u64 {
        match self {
            Self::Thread { key } => key.account_generation,
            Self::GoatBot {
                account_generation, ..
            } => *account_generation,
        }
    }

    /// True when frames from `source_thread` belong to this scope.
    pub fn accepts(&self, source_thread: &str) -> bool {
        match self {
            Self::Thread { key } => key.thread_id == source_thread,
            Self::GoatBot { .. } => !source_thread.is_empty(),
        }
    }
}

/// One streamed item: the thread its frames came from, the run it was first streamed in (`None`
/// before any `run.started` is held) and its item id. A reused item id in a later run is a new key.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemKey {
    pub source_thread: String,
    pub run_id: Option<String>,
    pub item_id: String,
}

/// Which held value of an item a change is about: its live text (assistant, reasoning, plan, widget)
/// or its tool output (`command_output`, `file_change_output`). One item id can have both.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StreamLane {
    Text,
    ToolOutput,
}

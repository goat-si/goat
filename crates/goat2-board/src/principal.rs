//! Who is calling, as the host authenticated it. Contract inputs never carry an author: the store
//! derives the event author, provenance and hop from this value.

use goat2_contracts::{BoardTrustPartition, ThreadId};

/// The authenticated caller of a board operation. Only the host constructs it (from the calling
/// thread's identity or the person's session); an external channel can never be [Self::Person].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AuthenticatedPrincipal {
    /// The person using GOAT (always the personal partition).
    Person,
    /// A thread acting on a board it belongs to.
    Thread {
        thread_key: ThreadId,
        partition: BoardTrustPartition,
    },
    /// The host itself (membership changes, tombstones).
    System,
}

impl AuthenticatedPrincipal {
    pub fn thread(thread_key: ThreadId, partition: BoardTrustPartition) -> Self {
        Self::Thread {
            thread_key,
            partition,
        }
    }

    pub fn personal_thread(thread_key: ThreadId) -> Self {
        Self::thread(thread_key, BoardTrustPartition::Personal)
    }

    /// The caller's partition.
    pub fn partition(&self) -> BoardTrustPartition {
        match self {
            Self::Thread { partition, .. } => *partition,
            Self::Person | Self::System => BoardTrustPartition::Personal,
        }
    }

    pub fn thread_key(&self) -> Option<&ThreadId> {
        match self {
            Self::Thread { thread_key, .. } => Some(thread_key),
            Self::Person | Self::System => None,
        }
    }

    /// Stable key for idempotency: the same caller retrying gets the same key.
    pub fn idempotency_key(&self) -> String {
        match self {
            Self::Person => "person".to_owned(),
            Self::System => "system".to_owned(),
            Self::Thread { thread_key, .. } => format!("thread:{}", thread_key.as_str()),
        }
    }
}

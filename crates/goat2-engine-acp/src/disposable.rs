//! Proof that GOAT made a session for one answer (a title, a model check), for the agents that keep
//! their sessions on disk and cannot delete one.

use std::time::{SystemTime, UNIX_EPOCH};

/// Made before the agent starts and written beside the session once it has an id. What was there
/// before, or carries another token, is not GOAT's to remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisposableOwner {
    token: uuid::Uuid,
    opened_at_ms: u64,
}

impl DisposableOwner {
    #[expect(clippy::new_without_default, reason = "every owner is a new one")]
    pub fn new() -> Self {
        Self {
            token: uuid::Uuid::new_v4(),
            opened_at_ms: unix_ms(SystemTime::now()),
        }
    }

    /// Names the session's private folder.
    pub fn token(&self) -> uuid::Uuid {
        self.token
    }

    pub(crate) fn opened_at_ms(&self) -> u64 {
        self.opened_at_ms
    }

    /// What the mark beside the session holds.
    pub(crate) fn to_mark(&self) -> String {
        format!("{}\n{}\n", self.token, self.opened_at_ms)
    }

    /// The owner a mark names. None for the empty marks of older versions and anything else.
    pub(crate) fn from_mark(mark: &str) -> Option<Self> {
        let mut lines = mark.lines();
        let owner = Self {
            token: lines.next()?.parse().ok()?,
            opened_at_ms: lines.next()?.parse().ok()?,
        };
        (owner.to_mark() == mark).then_some(owner)
    }
}

pub(crate) fn unix_ms(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_names_its_owner_and_nothing_else_does() {
        let owner = DisposableOwner::new();
        assert_eq!(
            DisposableOwner::from_mark(&owner.to_mark()),
            Some(owner.clone())
        );
        assert_ne!(owner, DisposableOwner::new());
        for other in ["", "\n", "x\n1\n", &format!("{}\n", owner.token())] {
            assert_eq!(DisposableOwner::from_mark(other), None, "{other:?}");
        }
    }
}

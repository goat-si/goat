//! The stored card document and the bound its text fields are checked against.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::ThreadCard;
use crate::log::Fold;

/// `threads/<threadId>/card.json`: `{"v":1,"card":ThreadCard,"fold":Fold}`, replaced atomically. `v` is
/// [crate::limits::CARD_FILE_PENDING_HANDOFF_VERSION] (2) while the fold holds a pending handoff
/// ([CardFile::version_for]; C5-24). A card with a goal uses
/// [crate::limits::CARD_FILE_GOAL_VERSION]; the card index row stores the same document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CardFile {
    pub v: u32,
    pub card: ThreadCard,
    pub fold: Fold,
}

impl CardFile {
    /// A card file at [CardFile::version_for_card] its card and fold.
    pub fn new(card: ThreadCard, fold: Fold) -> Self {
        Self {
            v: Self::version_for_card(&card, &fold),
            card,
            fold,
        }
    }

    /// `v` for a card file holding this fold: [crate::limits::CARD_FILE_BRANCH_VERSION] while
    /// branch state is present, else [crate::limits::CARD_FILE_PENDING_HANDOFF_VERSION] while a
    /// handoff is pending, else [crate::limits::CARD_FILE_FORMAT_VERSION].
    pub fn version_for(fold: &Fold) -> u32 {
        if fold.branch_state.is_some() {
            crate::limits::CARD_FILE_BRANCH_VERSION
        } else if fold.pending_handoff.is_some() {
            crate::limits::CARD_FILE_PENDING_HANDOFF_VERSION
        } else {
            crate::limits::CARD_FILE_FORMAT_VERSION
        }
    }

    /// Version a cached card and its fold: branch state (v4) wins over goal (v3), pending handoff
    /// (v2), and baseline (v1).
    pub fn version_for_card(card: &ThreadCard, fold: &Fold) -> u32 {
        if fold.branch_state.is_some() {
            crate::limits::CARD_FILE_BRANCH_VERSION
        } else if card.goal.is_some() {
            crate::limits::CARD_FILE_GOAL_VERSION
        } else {
            Self::version_for(fold)
        }
    }
}

/// A text field above its bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitViolation {
    pub field: &'static str,
    pub max: usize,
    pub actual: usize,
}

impl std::fmt::Display for LimitViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} has {} characters, limit {}",
            self.field, self.actual, self.max
        )
    }
}

impl std::error::Error for LimitViolation {}

pub(super) fn check_chars(
    field: &'static str,
    value: &str,
    max: usize,
) -> Result<(), LimitViolation> {
    let actual = value.chars().count();
    if actual > max {
        Err(LimitViolation { field, max, actual })
    } else {
        Ok(())
    }
}

//! When a board event wakes the owner's model. Kept inside the board store; the parent link's wire
//! wake policy is not changed.

use goat2_contracts::{BoardEvent, BoardEventKind, BoardMemberId, ParentWakePolicy};
use serde::{Deserialize, Serialize};
/// Internal policy; the parent policy wire format is unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoardEffectiveWakePolicy {
    BoardOnly,
    EscalationOnly,
    Always,
}
impl BoardEffectiveWakePolicy {
    pub fn from_parent(policy: &ParentWakePolicy) -> Self {
        match policy {
            ParentWakePolicy::EscalationOnly => Self::EscalationOnly,
            ParentWakePolicy::Always | ParentWakePolicy::Unknown(_) => Self::Always,
        }
    }
    pub fn wakes_owner(&self, event: &BoardEvent, owner_member: &BoardMemberId) -> bool {
        let addressed = event.broadcast || event.to.contains(owner_member);
        let emergency = event.kind == BoardEventKind::Emergency;
        let escalation = emergency || event.kind == BoardEventKind::Blocked || event.urgent;
        match self {
            Self::BoardOnly => emergency,
            Self::EscalationOnly => escalation || (addressed && event.kind == BoardEventKind::Ask),
            Self::Always => escalation || addressed,
        }
    }
}

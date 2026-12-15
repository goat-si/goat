//! Delivery receipts only move forward: posted, queued, accepted, read, resolved.

use goat2_contracts::{BoardDeliveryState, BoardEventId, BoardMemberId, ThreadId};
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryStep {
    Advanced(BoardDeliveryState),
    Unchanged(BoardDeliveryState),
}
pub fn advance(current: BoardDeliveryState, requested: BoardDeliveryState) -> DeliveryStep {
    if requested > current {
        DeliveryStep::Advanced(requested)
    } else {
        DeliveryStep::Unchanged(current)
    }
}
pub fn ackable(requested: BoardDeliveryState) -> bool {
    matches!(
        requested,
        BoardDeliveryState::Read | BoardDeliveryState::Resolved
    )
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryIntent {
    pub event_id: BoardEventId,
    pub member_id: BoardMemberId,
    pub thread_key: ThreadId,
    pub urgent: bool,
}

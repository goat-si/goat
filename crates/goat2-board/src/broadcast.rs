//! `@all` broadcast guard: only the person or the owner may broadcast, to at most
//! [BOARD_BROADCAST_MAX_MEMBERS] active members, once per [BROADCAST_COOLDOWN_MS]. The store passes its
//! O(1) active count; this module never scans members.

use crate::{
    BoardError, BoardResult,
    limits::{BOARD_BROADCAST_MAX_MEMBERS, BROADCAST_COOLDOWN_MS},
};
use goat2_contracts::BoardPrincipal;
use serde::{Deserialize, Serialize};
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastGuard {
    last_at_ms: Option<u64>,
}
impl BroadcastGuard {
    pub fn check(
        &self,
        author: &BoardPrincipal,
        author_is_owner: bool,
        active_eligible: usize,
        now_ms: u64,
    ) -> BoardResult<()> {
        let may_broadcast = match author {
            BoardPrincipal::Person => true,
            BoardPrincipal::Member { .. } => author_is_owner,
            BoardPrincipal::System => false,
        };
        if !may_broadcast {
            return Err(BoardError::BroadcastDenied {
                reason: "only the person or owner may broadcast".into(),
                retry_after_ms: None,
            });
        }
        if active_eligible > BOARD_BROADCAST_MAX_MEMBERS {
            return Err(BoardError::BroadcastDenied {
                reason: "too many recipients".into(),
                retry_after_ms: None,
            });
        }
        if let Some(last) = self.last_at_ms {
            let elapsed = now_ms.saturating_sub(last);
            if elapsed < BROADCAST_COOLDOWN_MS {
                return Err(BoardError::BroadcastDenied {
                    reason: "broadcast cooldown".into(),
                    retry_after_ms: Some(BROADCAST_COOLDOWN_MS - elapsed),
                });
            }
        }
        Ok(())
    }
    pub fn record(&mut self, now_ms: u64) {
        self.last_at_ms = Some(now_ms);
    }
}

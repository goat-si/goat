//! Board alerts for outbound webhooks (B-07): a live view on the board effect hub that hands every
//! new post to the host's [OutboundWebhooks], which sends the escalating ones as `board.alert`.

use std::sync::Arc;

use goat2_board::store::{PostOutcome, TombstoneOutcome};
use goat2_contracts::BoardId;
use goat2_host_gateway::gateway::outbound_webhooks::OutboundWebhooks;

use super::BoardEffects;

/// Registered with [super::BoardEffectHub::register]; it wakes nobody.
pub struct OutboundBoardAlerts(pub Arc<OutboundWebhooks>);

impl BoardEffects for OutboundBoardAlerts {
    fn post_committed(&self, _board_id: &BoardId, outcome: &PostOutcome) {
        self.0
            .board_post(&outcome.result.event, outcome.result.replayed);
    }

    fn tombstoned(&self, _board_id: &BoardId, _outcome: &TombstoneOutcome) {}
}

//! What the owner can be told about public webhooks: which relays this Hub reaches, whether they serve this account, and
//! what happens to a delivery for one route right now.

use goat2_host_core::gateway::store::PublicWebhookRoute;
use goat2_pen_proto::webhook::OfflineOffer;
use serde::Serialize;

/// What one connected relay offers this Hub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RelayOffer {
    /// It serves webhooks and has not said yet whether it serves this account's.
    Waiting,
    /// It serves webhooks, and this account's plan does not include them.
    NotEntitled,
    Offered {
        account_id: String,
        public_host: String,
        max_body_bytes: u32,
        /// How long it keeps deliveries for an offline Hub at most. None when it can not.
        offline_max_ttl_secs: Option<u32>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayStatus {
    pub relay: String,
    pub offer: RelayOffer,
}

/// Where a delivery for a route goes now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RouteState {
    /// To this Hub.
    Active,
    /// To this Hub, after the ones the relay kept while it was offline.
    Buffered {
        items: u32,
        bytes: u64,
        oldest_received_at_ms: Option<u64>,
    },
    /// Held for a move to another Hub.
    Moving,
    /// To another Hub.
    Elsewhere,
    /// Nowhere: the relay does not serve this account's webhooks.
    NotEntitled,
    /// The relay that serves the address is not connected. It may be keeping deliveries.
    Disconnected,
    /// The relay is connected and does not know the address yet.
    Unregistered,
}

/// Whether the relay behind an address follows a change of it yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayTold {
    Confirmed,
    /// The relay is away, or could not or would not do it. This Hub takes nothing for the old address any more and asks
    /// again. Until then the relay may still answer the old address with a success and keep what is sent there.
    Pending,
}

/// An address that was stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Revoked {
    /// False when the webhook had no address.
    pub was_open: bool,
    pub relay: RelayTold,
}

/// A new address in place of an old one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rotated {
    pub route: PublicWebhookRoute,
    pub relay: RelayTold,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteStatus {
    pub webhook_id: String,
    pub public_host: String,
    pub state: RouteState,
    /// How long the owner lets a relay keep deliveries, in seconds. 0 for not at all.
    pub offline_ttl_secs: u32,
}

/// A relay's welcome on one uplink.
#[derive(Clone)]
pub(super) struct Welcome {
    pub(super) account_id: String,
    pub(super) public_host: String,
    pub(super) max_body_bytes: u32,
    pub(super) offline: Option<OfflineOffer>,
}

/// One uplink whose relay serves webhooks.
#[derive(Clone, Default)]
pub(super) struct Uplink {
    pub(super) relay: String,
    pub(super) welcome: Option<Welcome>,
    /// The relay said this account may not host webhooks. It can follow a welcome, when a plan ends.
    pub(super) not_entitled: bool,
}

impl Uplink {
    pub(super) fn status(&self) -> RelayStatus {
        let offer = match &self.welcome {
            _ if self.not_entitled => RelayOffer::NotEntitled,
            None => RelayOffer::Waiting,
            Some(welcome) => RelayOffer::Offered {
                account_id: welcome.account_id.clone(),
                public_host: welcome.public_host.clone(),
                max_body_bytes: welcome.max_body_bytes,
                offline_max_ttl_secs: welcome.offline.map(|o| o.max_ttl_secs),
            },
        };
        RelayStatus {
            relay: self.relay.clone(),
            offer,
        }
    }
}

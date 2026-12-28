//! What a phone's dials know about relays: which ones only stand by ([`RelayRoles`]), which just said that a machine is
//! off ([`OfflineMemory`]) and how long a machine is not looked for on the standby relays again ([`StandbyBackoff`]).

use super::offline_memory::{OfflineDial, OfflineMemory};
use super::pathrace::path_generation;
use super::standby_backoff::{StandbyBackoff, StandbyDial, WallClock};
use super::wire::{ChannelTag, compiled_relay_roles};
use goat2_pen_proto::relay_roles::{RelayRole, RelayRoles};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::SystemTime;

/// Shared by clones.
#[derive(Clone)]
pub struct DialPolicy {
    own_roles: Arc<RwLock<RelayRoles>>,
    offline: OfflineMemory,
    standby: StandbyBackoff,
    /// Opens every link in place of the network.
    #[cfg(test)]
    pub(super) connect: Option<super::client::TestConnect>,
}

impl DialPolicy {
    /// This build's roles and an empty memory. `wall` is the wall clock.
    pub fn new(wall: WallClock) -> Self {
        Self {
            own_roles: Arc::default(),
            offline: OfflineMemory::new(Arc::clone(&wall)),
            standby: StandbyBackoff::new(wall),
            #[cfg(test)]
            connect: None,
        }
    }

    /// The one every dial of the app shares. Opening the direct address file
    /// ([`super::direct_hints::DirectHintStore::open`]) gives it the file its standby waits are kept in.
    pub fn process() -> &'static Self {
        static PROCESS: OnceLock<DialPolicy> = OnceLock::new();
        PROCESS.get_or_init(|| Self::new(Arc::new(SystemTime::now)))
    }

    /// Names the relays that stand by beside those this build's list marks (`role=standby`), replacing the ones named
    /// before.
    pub fn set_standby_relays(&self, relays: &[String]) {
        let mut roles = RelayRoles::new();
        for url in relays {
            roles.set(url, RelayRole::Standby);
        }
        *self.own_roles.write().unwrap_or_else(|e| e.into_inner()) = roles;
    }

    /// The roles in force on `channel`.
    pub fn roles(&self, channel: ChannelTag) -> RelayRoles {
        compiled_relay_roles(channel)
            .overlaid(&self.own_roles.read().unwrap_or_else(|e| e.into_inner()))
    }

    /// The machines that were offline on a standby relay.
    pub fn standby(&self) -> &StandbyBackoff {
        &self.standby
    }

    /// Forgets `node_id`: the app no longer knows the machine.
    pub fn forget_node(&self, node_id: &str) {
        self.offline.forget_node(node_id);
        self.standby.clear(node_id);
    }

    /// Forgets every machine.
    pub fn forget_all(&self) {
        self.offline.forget_all();
        self.standby.clear_all();
    }

    /// Starts one dial. Only one that may be repeated on its own (`remembers_offline`) skips a relay for its last 4404s:
    /// a person waits for a pairing or an admission, and the machine's uplink may be registering right then.
    pub(super) fn dial(&self, node_id: &str, remembers_offline: bool) -> DialMemory {
        DialMemory {
            of: self.clone(),
            node_id: node_id.to_owned(),
            offline: remembers_offline.then(|| self.offline.dial(node_id, path_generation())),
            standby: self.standby.dial(node_id),
        }
    }
}

/// One dial's view of the [`DialPolicy`].
pub(super) struct DialMemory {
    of: DialPolicy,
    node_id: String,
    offline: Option<OfflineDial>,
    pub(super) standby: Arc<StandbyDial>,
}

impl DialMemory {
    /// Whether `relay` said twice in a row, a moment ago, that the machine is off.
    pub(super) fn is_offline(&self, relay: &str) -> bool {
        self.offline.as_ref().is_some_and(|o| o.is_offline(relay))
    }

    /// `relay` ended the dial before the machine answered, with `code` (0 when it had none).
    pub(super) fn relay_ended(&self, relay: &str, role: RelayRole, code: u16) {
        if let Some(o) = &self.offline {
            o.ended(relay, code);
        }
        if role == RelayRole::Standby && code == super::wire::close_code::OFFLINE {
            self.standby.offline();
        }
    }

    /// The dial reached the machine, on any path.
    pub(super) fn reached(&self) {
        self.of.offline.forget_node(&self.node_id);
        self.standby.reached();
    }

    #[cfg(test)]
    pub(super) fn connect(&self) -> Option<super::client::TestConnect> {
        self.of.connect.clone()
    }
}

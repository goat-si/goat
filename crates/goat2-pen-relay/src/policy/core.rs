//! [`Policy`]: the policy half of Go's `Server`, which the relay core (P3-A) builds once and asks at each upgrade, each
//! in-band renewal and each policy endpoint. It holds the policy settings, the relay's clock, the entitlement and JWT
//! verifiers, the revocation store and streams, the owner slot registry and the WS tickets. It never takes a core
//! lock: what it needs from live sockets it asks through [`super::sockets::SocketKicks`].

use std::fmt;
use std::sync::Arc;

use super::PolicyConfig;
use super::gotime::GoTime;
use super::jwt::JwtVerifier;
use super::ownerslot::OwnerSlotRegistry;
use super::revocation::{RevocationEvent, Revocations};
use super::verifier::EntitlementVerifier;
use super::ws_ticket::WsTickets;
use crate::clock::Clock;

/// Called when a revocation could not be stored because the store is full (`OnRevocationStoreFull`).
pub type StoreFullHook = Arc<dyn Fn(&RevocationEvent) + Send + Sync>;

/// The handles Go keeps on `Server` next to the policy settings.
#[derive(Clone, Default)]
pub struct PolicyHandles {
    /// `Entitlements`: verifies entitlement tokens; `None` takes none (an anonymous relay).
    pub entitlements: Option<Arc<EntitlementVerifier>>,
    /// `JWTVerifier`: revocation and owner-lineage JWTs on upgrades.
    pub jwt: Option<Arc<dyn JwtVerifier>>,
    /// `OnRevocationStoreFull`.
    pub on_revocation_store_full: Option<StoreFullHook>,
}

/// The relay's policy state.
pub struct Policy {
    pub(crate) config: PolicyConfig,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) entitlements: Option<Arc<EntitlementVerifier>>,
    pub(crate) jwt: Option<Arc<dyn JwtVerifier>>,
    pub(crate) on_store_full: Option<StoreFullHook>,
    pub(crate) revocations: Arc<Revocations>,
    pub(crate) owner_slots: OwnerSlotRegistry,
    pub(crate) tickets: WsTickets,
    /// `EnableV2Tunnel`: without the tunnel, `/v2/ws-ticket` is a 404.
    pub(crate) tunnel_enabled: bool,
}

impl fmt::Debug for Policy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Policy")
            .field("config", &self.config)
            .field("entitlements", &self.entitlements)
            .field("jwt", &self.jwt.is_some())
            .field("tunnel_enabled", &self.tunnel_enabled)
            .finish_non_exhaustive()
    }
}

impl Policy {
    /// The policy of a relay with `config`, `clock` (Go's `Server.Now`) and `handles`; `tunnel_enabled` is
    /// `TunnelConfig::enable_v2`.
    pub fn new(
        config: PolicyConfig,
        tunnel_enabled: bool,
        clock: Arc<dyn Clock>,
        handles: PolicyHandles,
    ) -> Self {
        Policy {
            revocations: Revocations::new(config.max_revocations(), config.revocation_ttl()),
            owner_slots: OwnerSlotRegistry::new(config.max_owner_slots()),
            tickets: WsTickets::default(),
            config,
            clock,
            entitlements: handles.entitlements,
            jwt: handles.jwt,
            on_store_full: handles.on_revocation_store_full,
            tunnel_enabled,
        }
    }

    /// The settings.
    pub fn config(&self) -> &PolicyConfig {
        &self.config
    }

    /// `clockNow`: the relay's clock, in UTC.
    pub fn now(&self) -> GoTime {
        GoTime::from_system(self.clock.now())
    }

    /// `entitlementNow`: the verifier's own clock when it has one, else the relay's.
    pub fn entitlement_now(&self) -> GoTime {
        match &self.entitlements {
            Some(v) => v.now_or(self.clock.as_ref()),
            None => self.now(),
        }
    }

    /// `Entitlements`.
    pub fn entitlements(&self) -> Option<&Arc<EntitlementVerifier>> {
        self.entitlements.as_ref()
    }

    /// `RevocationStore` and the stream subscribers.
    pub fn revocations(&self) -> &Arc<Revocations> {
        &self.revocations
    }

    /// `OwnerSlots`.
    pub fn owner_slots(&self) -> &OwnerSlotRegistry {
        &self.owner_slots
    }

    /// The pending WS tickets.
    pub fn tickets(&self) -> &WsTickets {
        &self.tickets
    }

    /// Close's part for the policy (`stopRevocation`): every revocation stream ends.
    pub fn close(&self) {
        self.revocations.stop();
    }
}

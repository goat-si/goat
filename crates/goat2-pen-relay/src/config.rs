//! `relay serve` settings mirror `relayserver.Server` (`relayserver.go:111-235`). Each section resolves zero
//! values to Go defaults.

use crate::accounting::AccountingConfig;
use crate::budget::BudgetConfig;
use crate::contract::Limits;
use crate::policy::PolicyConfig;
use crate::room::RoomConfig;
use crate::serve::ServeConfig;
use crate::transport::TransportConfig;
use crate::tunnel::TunnelConfig;
use crate::webhook_ingress::WebhookListenerConfig;

/// Go's `New(Limits{})` defaults to anonymous service with default caps and no tunnel, metering or quotas.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    /// Timeouts (`Limits`).
    pub limits: Limits,
    /// Public origin and socket caps.
    pub transport: TransportConfig,
    /// Pending and active sessions per node.
    pub room: RoomConfig,
    /// Queued and reading memory.
    pub budget: BudgetConfig,
    /// `/v2/tunnel`.
    pub tunnel: TunnelConfig,
    /// Entitlements, WS tickets, revocations, owner slots and proxies.
    pub policy: PolicyConfig,
    /// Metering, quotas and the traffic log's node list.
    pub accounting: AccountingConfig,
    /// Admin endpoints on the public listener.
    pub serve: ServeConfig,
    /// The public webhook listener; none unless configured.
    pub webhook_ingress: Option<WebhookListenerConfig>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_zero_config_is_an_anonymous_relay_with_default_caps() {
        let c = Config::default();
        assert_eq!(c.limits.resolved(), Limits::DEFAULT);
        assert!(c.transport.public_origin.is_empty());
        assert_eq!(c.transport.max_sockets(), 4096);
        assert_eq!(c.room.max_active_per_node(), 512);
        assert_eq!(c.budget.max_queued(), 192 << 20);
        assert!(!c.tunnel.enable_v2);
        assert!(!c.policy.require_entitlement);
        assert!(!c.accounting.meter.metering());
        assert!(!c.accounting.quota.enabled());
        assert!(!c.serve.disable_public_admin);
        assert!(c.webhook_ingress.is_none());
    }
}

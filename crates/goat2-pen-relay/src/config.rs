//! Every setting Go keeps on `relayserver.Server` (`relayserver.go:111-235`), one section per lane. Each section
//! lives in its lane's folder, so a lane adds a setting without editing this file. A zero number means the default,
//! as in Go; each section resolves its own defaults with Go's rules. `relay serve` (P3-D) fills it from flags.
//!
//! Owner: P3-0, then the P3-A integrator.

use crate::accounting::AccountingConfig;
use crate::budget::BudgetConfig;
use crate::contract::Limits;
use crate::policy::PolicyConfig;
use crate::room::RoomConfig;
use crate::serve::ServeConfig;
use crate::transport::TransportConfig;
use crate::tunnel::TunnelConfig;
use crate::webhook_ingress::WebhookListenerConfig;

/// A relay's settings. The default is Go's zero `Server` after `New(Limits{})`: an anonymous relay with every cap
/// at its default, no tunnel, no metering and no quotas.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    /// Timeouts (`Limits`).
    pub limits: Limits,
    /// Public origin and socket caps (P3-A).
    pub transport: TransportConfig,
    /// Pending and active sessions per node (P3-A).
    pub room: RoomConfig,
    /// Queued and reading memory (P3-A).
    pub budget: BudgetConfig,
    /// `/v2/tunnel` (P3-B).
    pub tunnel: TunnelConfig,
    /// Entitlements, WS tickets, revocations, owner slots and proxies (P3-C).
    pub policy: PolicyConfig,
    /// Metering, quotas and the traffic log's node list (P3-C).
    pub accounting: AccountingConfig,
    /// Admin endpoints on the public listener (P3-D).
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

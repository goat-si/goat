//! Relay links: uplink slots, reach, wake (5 s poll, a jump over 10 s), relay recovery (three failed checks over
//! 30 s) and in-band renewal, over `goat2-pen-net`'s `uplink` and `tunnels`.
//!
//! Ports: `pen/internal/daemon/reach.go`, `relayrecovery.go`, `uplink_renew.go`, `wake.go`, the uplink slots of
//! `daemon.go:754-1125`, and the `shared.go` relay list rules P2-A delegates (`ValidRelays`, `CleanRelays`,
//! `DownloadRelayOf`, `setRelays`).
//!
//! [`LinksLane`] attaches it all through P2-A's [`Lane`] / [`Install`]: the [`LinkDriver`] the zero-relay gate starts
//! and stops (the gate itself, `reachLoop` and `meantToBeReached`, are P2-A's `runtime/reach.rs`), op `relays`
//! (coordinator decision 2026-12-18: P2-C's, not P2-B's), and one task that runs the wake and recovery loops and, on
//! stop, waits for every uplink task. What other lanes use is on [`Links`]: the session queue every uplink feeds
//! (P2-D), [`Links::note_member_relay`] (P2-D), [`Links::renew_uplinks`] and [`Entitlement`] (P2-G),
//! [`Links::reload_relays`] (P2-B's `reconnect`), [`Links::wakes`] (P2-F addresses, P2-G refresh, P2-D relay winners).
//!
//! The integrator line in `goat2-pen-cli`'s `up`:
//! `daemon.install(&LinksLane::new(LinkOptions::new(channel, env_bool(true, &[env("RELAY_RECOVERY")]))))`.
//!
//! Lock order (after P2-A's, `runtime/core.rs`): [`Links`]' relay-change lock, then P2-A's link lifecycle lock, then
//! [`Links`]' slot state, then the relay board and the hub. Network waits hold none of them.
//!
//! Owner: lane P2-C (links).
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").

#[cfg(all(test, unix))]
mod lifecycle_tests;
mod ops;
pub mod plan;
mod recovery;
mod renew;
mod slots;
mod standby;
mod wake;
mod webhook;

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::{Clock, SharedClock};
use goat2_pen_net::socket::NetEnv;
use goat2_pen_proto::wire::{ChannelTag, compiled_relays};

use crate::runtime::awake::AwakeClock;
use crate::runtime::{Install, Lane};

pub use self::ops::RELAYS_OP;
pub use self::plan::{RelayPlan, clean_relays, download_origin, download_relay_of, valid_relays};
pub use self::slots::Links;
pub use self::standby::{STANDBY_CLOSE_AFTER, STANDBY_OPEN_AFTER, STANDBY_OPEN_JITTER};
pub use self::wake::{WAKE_JUMP, WAKE_POLL, slept};

/// `defaultRelayFallbackAfter`.
pub const RELAY_FALLBACK_AFTER: Duration = Duration::from_secs(30);
/// `recoveryChecks`: checks that span the fallback delay.
pub const RECOVERY_CHECKS: u32 = 3;
/// `DefaultReplacedBackoff` and `DefaultReplacedMaxBackoff`: the next dial after a 4409.
pub const REPLACED_BACKOFF: Duration = Duration::from_secs(10);
pub const REPLACED_MAX_BACKOFF: Duration = Duration::from_secs(60);
/// `defaultUplinkRenewGap`, `defaultUplinkRenewTimeout`.
pub const RENEW_GAP: Duration = Duration::from_secs(3);
pub const RENEW_TIMEOUT: Duration = Duration::from_secs(20);

/// The entitlement the uplinks present (P2-G's refresh loop). D7a refuses every entitlement today, so a node runs
/// without one: no token, nothing to do on a refusal.
pub trait Entitlement: Send + Sync {
    /// The JWT sent on each dial ("" sends none).
    fn token(&self) -> String;
    /// The relay refused the upgrade (401, 403) or ended a live uplink 4403 (`onUplinkAuthRejected`).
    fn rejected(&self, _status: u16) {}
}

/// The clock of the wake check on a real machine: sleeps on tokio's timer, the awake reading from P2-A's
/// [`AwakeClock`] (it stops while the machine sleeps, on Windows too) and the system wall clock.
#[derive(Debug)]
pub struct AwakeSystemClock {
    base: Instant,
    awake: AwakeClock,
}

impl Default for AwakeSystemClock {
    fn default() -> Self {
        AwakeSystemClock {
            base: Instant::now(),
            awake: AwakeClock::new(),
        }
    }
}

impl Clock for AwakeSystemClock {
    fn now(&self) -> Instant {
        self.base + self.awake.elapsed()
    }

    fn wall(&self) -> SystemTime {
        SystemTime::now()
    }

    fn sleep(&self, d: Duration) -> BoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(d))
    }
}

/// The links' settings (Go's `Options` fields of this lane; tests shorten the delays).
#[derive(Clone)]
pub struct LinkOptions {
    /// This build's relay list for relay recovery (`FallbackRelays`; None turns recovery off).
    pub fallback_relays: Option<Vec<String>>,
    /// `RelayFallbackAfter`.
    pub relay_fallback_after: Duration,
    /// `ReplacedBackoff`, `ReplacedMaxBackoff`.
    pub replaced_backoff: Duration,
    pub replaced_max_backoff: Duration,
    /// `UplinkRenewGap`, `UplinkRenewTimeout`.
    pub renew_gap: Duration,
    pub renew_timeout: Duration,
    /// The uplinks' clock, TLS and jitter.
    pub net: NetEnv,
    /// The wake, recovery and renewal timers: sleeps, the awake reading (`now`) and the wall reading (`wall`). Go's
    /// `WakeTicks`, `Awake` and `Now`; tests pass a `ManualClock`.
    pub clock: SharedClock,
    /// P2-G's entitlement (None: no token).
    pub entitlement: Option<Arc<dyn Entitlement>>,
}

impl std::fmt::Debug for LinkOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkOptions")
            .field("fallback_relays", &self.fallback_relays)
            .field("relay_fallback_after", &self.relay_fallback_after)
            .finish_non_exhaustive()
    }
}

impl LinkOptions {
    /// Production settings for `channel`; `recovery` is `GOAT2_PEN_RELAY_RECOVERY` (on unless "off").
    pub fn new(channel: ChannelTag, recovery: bool) -> Self {
        LinkOptions {
            fallback_relays: recovery.then(|| compiled_relays(channel)),
            relay_fallback_after: RELAY_FALLBACK_AFTER,
            replaced_backoff: REPLACED_BACKOFF,
            replaced_max_backoff: REPLACED_MAX_BACKOFF,
            renew_gap: RENEW_GAP,
            renew_timeout: RENEW_TIMEOUT,
            net: NetEnv::system(),
            clock: Arc::new(AwakeSystemClock::default()),
            entitlement: None,
        }
    }
}

/// The lane.
#[derive(Debug, Clone)]
pub struct LinksLane(Arc<Links>);

impl LinksLane {
    pub fn new(opts: LinkOptions) -> Self {
        LinksLane(Links::new(opts, goat2_pen_net::uplink::AcceptQueue::new()))
    }

    /// A lane whose uplinks hand their relay sessions to `accept` (the sessions lane's queue, P2-D, which the
    /// direct listener shares too: Go's one `d.accept`).
    pub fn with_accept(opts: LinkOptions, accept: Arc<goat2_pen_net::uplink::AcceptQueue>) -> Self {
        LinksLane(Links::new(opts, accept))
    }

    /// What other lanes and tests reach the links through.
    pub fn links(&self) -> &Arc<Links> {
        &self.0
    }
}

impl Lane for LinksLane {
    fn name(&self) -> &'static str {
        "links"
    }

    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        let links = Arc::clone(&self.0);
        links.attach(at.core())?;
        at.links(Arc::clone(&links) as Arc<dyn crate::runtime::ports::LinkDriver>)?;
        at.op(RELAYS_OP, ops::handler(Arc::clone(&links)))?;
        at.op(
            goat2_pen_proto::webhook::ATTACH_OP,
            webhook::handler(Arc::clone(&links)),
        )?;
        at.task(Box::new(move |core, stop| {
            Box::pin(async move { links.serve(core, stop).await })
        }));
        Ok(())
    }
}

/// Go's `%v` of a duration rounded to the second (`1m0s`, `15s`, `0s`).
pub(crate) fn go_secs(d: Duration) -> String {
    let s = (d.as_millis() + 500) / 1000;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    match (h, m) {
        (0, 0) => format!("{s}s"),
        (0, _) => format!("{m}m{s}s"),
        _ => format!("{h}h{m}m{s}s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_durations() {
        assert_eq!(go_secs(Duration::from_millis(400)), "0s");
        assert_eq!(go_secs(Duration::from_millis(9_600)), "10s");
        assert_eq!(go_secs(Duration::from_secs(60)), "1m0s");
        assert_eq!(go_secs(Duration::from_secs(3725)), "1h2m5s");
    }

    #[test]
    fn production_options_follow_the_channel_list() {
        let o = LinkOptions::new(ChannelTag::Release, true);
        assert_eq!(
            o.fallback_relays,
            Some(compiled_relays(ChannelTag::Release))
        );
        assert!(
            LinkOptions::new(ChannelTag::Dev, false)
                .fallback_relays
                .is_none()
        );
        let c = AwakeSystemClock::default();
        assert!(c.now() >= c.base);
    }
}

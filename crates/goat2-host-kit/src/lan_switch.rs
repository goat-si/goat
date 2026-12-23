//! Connections on this network (docs/design/pen-lan-off.md, owner decision 2026-12-07): what the host wants Pen's
//! direct LAN listener to do, from the person's setting, an open Add a machine dialog (a lease) and the platform.
//! Pure state; the Pen service applies it with op `direct.set` and adopts Pen's one-time advice (rule 5).

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use goat2_contracts::{DirectMode, LanConnectionsStatus};
use tokio::sync::watch;

/// Whether the host drives Pen's switch yet: the split-feature switch (docs/lanes/PART1.md), on with the web half
/// (Settings › Machines switch, Add a machine lease, code-join discovery). goat2-host pen_lan::LIVE follows it.
pub const HOST_DRIVES_SWITCH: bool = true;

/// How long a lease holds without renewal: a crashed window cannot leave the listener open (rule 4 B).
pub const LEASE_TTL: Duration = Duration::from_secs(10 * 60);

/// How often the host renews Pen's code join rendezvous while a lease is live (Pen keeps it 10 minutes per call).
pub const RENDEZVOUS_REFRESH: Duration = Duration::from_secs(60);

/// A lan listener that failed to open (a port briefly taken) is asked again this many times at most, the first after
/// BIND_RETRY_FIRST, doubling up to BIND_RETRY_MAX_WAIT; then it waits for a change (setting, lease, new run).
pub const BIND_RETRY_ATTEMPTS: u32 = 8;
pub const BIND_RETRY_FIRST: Duration = Duration::from_secs(2);
pub const BIND_RETRY_MAX_WAIT: Duration = Duration::from_secs(60);

/// The reason shown while connections are on and Pen's advice for this run is "lan" (rule 5): no usable relay, and
/// other machines or phones reach this one directly, so turning it off would disconnect them.
pub const REASON_RELAYLESS: &str = "relayless";

/// Windows is relay only (rule 3): no listener beyond loopback and no LAN discovery. Its tailnet mode runs behind
/// Tailscale's own `tailscale serve` route to a loopback listener (Pen contract v1.17), and its Add a machine lease
/// opens only the code join rendezvous on the relays (option C).
pub fn relay_only() -> bool {
    cfg!(windows)
}

/// What the host does about Pen's code join rendezvous (option C, `join.code.relay`) now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RendezvousStep {
    /// Open it, or renew it (a lease is live and it was last sent RENDEZVOUS_REFRESH ago or never).
    Open,
    /// Close it: the last lease ended.
    Close,
    /// Nothing to send.
    Keep,
}

/// The rendezvous follows the Add a machine leases on every platform: open while one is live, renewed every
/// RENDEZVOUS_REFRESH (sent_at: when it was last opened or renewed), closed once after the last one ends.
pub fn rendezvous_step(leased: bool, sent_at: Option<Instant>, now: Instant) -> RendezvousStep {
    match (leased, sent_at) {
        (true, None) => RendezvousStep::Open,
        (true, Some(at)) if now.saturating_duration_since(at) >= RENDEZVOUS_REFRESH => {
            RendezvousStep::Open
        }
        (false, Some(_)) => RendezvousStep::Close,
        _ => RendezvousStep::Keep,
    }
}

#[derive(Default)]
struct Inner {
    leases: HashMap<String, Instant>,
    direct: Option<String>,
    direct_error: Option<String>,
    direct_mode: Option<DirectMode>,
    advice: Option<String>,
    /// When the code join rendezvous was last opened or renewed (option C); None while closed.
    rendezvous_sent: Option<Instant>,
}

/// The host's switch state. Every change bumps a generation that the Pen service waits on.
pub struct LanSwitch {
    inner: Mutex<Inner>,
    changed: watch::Sender<u64>,
    relay_only: bool,
}

impl Default for LanSwitch {
    fn default() -> Self {
        Self::new(relay_only())
    }
}

impl LanSwitch {
    pub fn new(relay_only: bool) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            changed: watch::channel(0).0,
            relay_only,
        }
    }

    fn bump(&self) {
        self.changed.send_modify(|g| *g += 1);
    }

    /// Wakes on every change (lease, report, reason).
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub fn is_relay_only(&self) -> bool {
        self.relay_only
    }

    /// Takes or renews lease id until now + LEASE_TTL. On a relay-only host it opens no listener (desired), only the
    /// code join rendezvous.
    pub fn lease(&self, id: &str, now: Instant) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .leases
            .insert(id.to_owned(), now + LEASE_TTL);
        self.bump();
        true
    }

    /// Ends lease id (the dialog closed).
    pub fn release(&self, id: &str) {
        if self
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .leases
            .remove(id)
            .is_some()
        {
            self.bump();
        }
    }

    /// The rendezvous step at now (rendezvous_step), recording an Open as sent now and a Close as closed.
    pub fn rendezvous_due(&self, now: Instant) -> RendezvousStep {
        let leased = self.lease_active(now);
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let step = rendezvous_step(leased, inner.rendezvous_sent, now);
        match step {
            RendezvousStep::Open => inner.rendezvous_sent = Some(now),
            RendezvousStep::Close => inner.rendezvous_sent = None,
            RendezvousStep::Keep => {}
        }
        step
    }

    /// Whether any lease is live at now; expired ones are dropped, and dropping one wakes subscribers (host_status).
    pub fn lease_active(&self, now: Instant) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let before = inner.leases.len();
        inner.leases.retain(|_, until| *until > now);
        let (active, dropped) = (!inner.leases.is_empty(), inner.leases.len() != before);
        drop(inner);
        if dropped {
            self.bump();
        }
        active
    }

    /// The earliest lease expiry, so the service wakes to drop it.
    pub fn next_expiry(&self) -> Option<Instant> {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .leases
            .values()
            .min()
            .copied()
    }

    /// Pen's last answer about its listener: its state, why it failed, and (Pen v1.16) the mode in force.
    pub fn report(
        &self,
        direct: Option<String>,
        direct_error: Option<String>,
        direct_mode: Option<DirectMode>,
    ) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if inner.direct != direct
            || inner.direct_error != direct_error
            || inner.direct_mode != direct_mode
        {
            inner.direct = direct;
            inner.direct_error = direct_error;
            inner.direct_mode = direct_mode;
            drop(inner);
            self.bump();
        }
    }

    /// Pen's last reported listener state ("off", "failed" or its address), None before a v1.12 Pen reports.
    pub fn direct(&self) -> Option<String> {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .direct
            .clone()
    }

    /// A Pen service run ended: what its Pen reported (listener, failure, mode, advice, rendezvous) no longer holds.
    pub fn forget_pen(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let had = inner.direct.is_some()
            || inner.direct_error.is_some()
            || inner.direct_mode.is_some()
            || inner.advice.is_some()
            || inner.rendezvous_sent.is_some();
        inner.direct = None;
        inner.direct_error = None;
        inner.direct_mode = None;
        inner.advice = None;
        // the next run's Pen holds no rendezvous: a live lease opens it there at once
        inner.rendezvous_sent = None;
        drop(inner);
        if had {
            self.bump();
        }
    }

    /// The mode Pen last reported in force, None before a v1.16 Pen reports one.
    pub fn direct_mode(&self) -> Option<DirectMode> {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .direct_mode
    }

    /// Pen's advice for this run ("off" or "lan"), None while undecided or from a Pen older than v1.12. The status
    /// derives its reason from it, so nothing about the reason is stored and it stays true across restarts and later
    /// changes (slice 2a review r1).
    pub fn advise(&self, advice: Option<String>) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if inner.advice != advice {
            inner.advice = advice;
            drop(inner);
            self.bump();
        }
    }

    /// What Pen's listener mode should be: None while the setting is undecided and no lease asks (Pen keeps what it
    /// started with until its advice decides, rule 5); on a relay-only host tailnet when the person chose it (Pen
    /// listens on loopback behind tailscale serve) and off otherwise, whatever the leases; lan while a lease is live
    /// (code join may come over the LAN); else the person's mode (HostSettings::direct_mode_setting).
    pub fn desired(&self, setting: Option<DirectMode>, now: Instant) -> Option<DirectMode> {
        if self.relay_only {
            return Some(if setting == Some(DirectMode::Tailnet) {
                DirectMode::Tailnet
            } else {
                DirectMode::Off
            });
        }
        if self.lease_active(now) {
            return Some(DirectMode::Lan);
        }
        setting
    }

    /// The value the host passes in GOAT2_PEN_DIRECT when it starts Pen, given the value the host itself inherited
    /// (inherited): "off" when the switch wants it off; "tailnet" for tailnet (Pen binds its Tailscale addresses at
    /// the channel's port, never an inherited address); while undecided, which only an existing node migrating on its
    /// first start after the update is (a fresh install is settled off before its first Pen starts, goat2-host
    /// pen_lan::LanParts::settle_fresh_install), the inherited value when one is set and "lan" otherwise, so a relayless
    /// fleet or a phone paired directly keeps working until Pen's advice decides (rule 5; slice 2b review r2); when on,
    /// an inherited custom address (an operator's choice) and "lan" otherwise.
    pub fn spawn_value(
        &self,
        setting: Option<DirectMode>,
        now: Instant,
        inherited: Option<&str>,
    ) -> String {
        let inherited = inherited.map(str::trim).filter(|v| !v.is_empty());
        match self.desired(setting, now) {
            Some(DirectMode::Off) => "off".to_owned(),
            Some(DirectMode::Tailnet) => "tailnet".to_owned(),
            None => inherited.unwrap_or("lan").to_owned(),
            Some(DirectMode::Lan) => match inherited {
                Some(v) if !is_direct_keyword(v) => v.to_owned(),
                _ => "lan".to_owned(),
            },
        }
    }

    /// The setting migration stores from Pen's advice (rule 5): Windows is always off; "lan" keeps it on. None for an
    /// unknown advice. Pure: the one write is the settings update that stores it.
    pub fn adopt_advice(&self, advice: &str) -> Option<bool> {
        if self.relay_only {
            return Some(false);
        }
        match advice {
            "lan" => Some(true),
            "off" => Some(false),
            _ => None,
        }
    }

    /// host_status.lanConnections.
    pub fn status(&self, setting: Option<DirectMode>, now: Instant) -> LanConnectionsStatus {
        let leased = self.lease_active(now);
        let desired = self.desired(setting, now);
        let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        // Undecided: what Pen reports (an operator's inherited value may have it listening).
        let enabled = desired.map_or_else(
            || {
                inner
                    .direct
                    .as_deref()
                    .is_some_and(|d| d != "off" && d != "failed")
            },
            |m| m != DirectMode::Off,
        );
        let mode = if self.relay_only { desired } else { setting };
        LanConnectionsStatus {
            enabled,
            setting: mode.map(|m| m == DirectMode::Lan),
            mode,
            leased,
            // Something reaches this machine directly and no relay is usable: turning direct connections off (from
            // lan or tailnet) would disconnect it.
            reason: (matches!(setting, Some(DirectMode::Lan | DirectMode::Tailnet))
                && !self.relay_only
                && inner.advice.as_deref() == Some("lan"))
            .then(|| REASON_RELAYLESS.to_owned()),
            relay_only: self.relay_only,
            direct: inner.direct.clone(),
            direct_error: inner.direct_error.clone(),
        }
    }
}

/// GOAT2_PEN_DIRECT's keywords (pen/internal/cli/common.go directListen); anything else is an address.
fn is_direct_keyword(v: &str) -> bool {
    matches!(
        v.to_ascii_lowercase().as_str(),
        "lan" | "on" | "tailnet" | "off" | "none" | "false" | "0"
    )
}

/// Whether Pen's listeners differ from want. A Pen v1.16 reports its mode (have_mode), and only a different mode is
/// sent again: a tailnet mode with no Tailscale address yet, or a failed open, is Pen's to retry (its tailnet watcher)
/// or waits for a change, so a taken port does not spin. An older Pen reports its listener only (have: "off",
/// "failed" or its address): it knows lan and off, and tailnet is off for it.
pub fn needs_set(want: DirectMode, have: &str, have_mode: Option<DirectMode>) -> bool {
    if let Some(mode) = have_mode {
        return mode != want;
    }
    let want = want == DirectMode::Lan;
    let open = have != "off" && have != "failed";
    want != open && !(want && have == "failed")
}

/// Asking a lan listener whose open failed again (a port briefly taken), apart from needs_set: at most
/// BIND_RETRY_ATTEMPTS times, the first BIND_RETRY_FIRST after the failure was seen, each wait doubling up to
/// BIND_RETRY_MAX_WAIT. Anything but (lan wanted, "failed" reported) starts it over, so a change of setting, a lease
/// or the listener opening gives a later failure its full set of retries again.
#[derive(Debug, Default)]
pub struct BindRetry {
    attempts: u32,
    next_at: Option<tokio::time::Instant>,
}

/// What [BindRetry::step] says to do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindStep {
    /// Send direct.set again now.
    Send,
    /// Look again at this time.
    WaitUntil(tokio::time::Instant),
    /// Nothing to retry (no failure, or its retries are spent until a change).
    Idle,
}

impl BindRetry {
    pub fn step(&mut self, want: DirectMode, have: &str, now: tokio::time::Instant) -> BindStep {
        if want != DirectMode::Lan || have != "failed" {
            *self = Self::default();
            return BindStep::Idle;
        }
        match self.next_at {
            Some(at) if now < at => BindStep::WaitUntil(at),
            Some(_) => {
                self.attempts += 1;
                self.next_at = None;
                BindStep::Send
            }
            None if self.attempts >= BIND_RETRY_ATTEMPTS => BindStep::Idle,
            None => {
                let wait = BIND_RETRY_FIRST
                    .saturating_mul(1u32 << self.attempts.min(16))
                    .min(BIND_RETRY_MAX_WAIT);
                let at = now + wait;
                self.next_at = Some(at);
                BindStep::WaitUntil(at)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_real_difference_asks_pen_to_change() {
        use DirectMode::{Lan, Off, Tailnet};
        // A Pen older than v1.16: lan and off only, tailnet is off for it.
        assert!(needs_set(Lan, "off", None));
        assert!(!needs_set(Lan, "[::]:47021", None));
        assert!(
            !needs_set(Lan, "failed", None),
            "a failed open waits for the next change"
        );
        assert!(needs_set(Off, "[::]:47021", None));
        assert!(!needs_set(Off, "off", None));
        assert!(!needs_set(Off, "failed", None));
        assert!(needs_set(Tailnet, "[::]:47021", None));
        assert!(
            !needs_set(Tailnet, "off", None),
            "an older Pen cannot do tailnet and stays off"
        );
        // A Pen v1.16 reports its mode: only a different mode is sent.
        assert!(needs_set(Tailnet, "off", Some(Off)));
        assert!(needs_set(Lan, "100.101.1.2:47021", Some(Tailnet)));
        assert!(needs_set(Tailnet, "[::]:47021", Some(Lan)));
        assert!(
            !needs_set(Tailnet, "failed", Some(Tailnet)),
            "tailnet without a Tailscale address is Pen's watcher's to retry"
        );
        assert!(!needs_set(Lan, "[::]:47021", Some(Lan)));
        assert!(!needs_set(Off, "off", Some(Off)));
    }

    #[test]
    fn desired_follows_platform_lease_and_setting() {
        let now = Instant::now();
        let s = LanSwitch::new(false);
        assert_eq!(
            s.desired(None, now),
            None,
            "undecided leaves Pen as it started"
        );
        assert_eq!(
            s.spawn_value(None, now, None),
            "lan",
            "an existing node migrating keeps listening until the advice decides (slice 2b review r2)"
        );
        assert_eq!(
            s.spawn_value(None, now, Some("off")),
            "off",
            "undecided keeps an inherited off"
        );
        assert_eq!(s.spawn_value(None, now, Some("127.0.0.1:9")), "127.0.0.1:9");
        assert_eq!(s.desired(Some(DirectMode::Off), now), Some(DirectMode::Off));
        assert_eq!(s.spawn_value(Some(DirectMode::Off), now, None), "off");
        assert_eq!(
            s.spawn_value(Some(DirectMode::Off), now, Some("0.0.0.0:9")),
            "off",
            "off wins over an inherited address"
        );
        assert_eq!(
            s.spawn_value(Some(DirectMode::Lan), now, Some("off")),
            "lan"
        );
        assert_eq!(
            s.spawn_value(Some(DirectMode::Lan), now, Some(" 127.0.0.1:9 ")),
            "127.0.0.1:9",
            "on keeps an operator's address"
        );
        assert!(s.lease("dialog-1", now));
        assert_eq!(
            s.desired(Some(DirectMode::Off), now),
            Some(DirectMode::Lan),
            "an open Add a machine dialog opens it"
        );
        assert_eq!(
            s.desired(Some(DirectMode::Off), now + LEASE_TTL),
            Some(DirectMode::Off),
            "an unrenewed lease ends"
        );
        assert!(s.lease("dialog-1", now));
        s.release("dialog-1");
        assert_eq!(s.desired(Some(DirectMode::Off), now), Some(DirectMode::Off));
    }

    #[test]
    fn windows_is_relay_only() {
        let now = Instant::now();
        let s = LanSwitch::new(true);
        assert_eq!(s.desired(Some(DirectMode::Lan), now), Some(DirectMode::Off));
        assert_eq!(s.spawn_value(None, now, Some("lan")), "off");
        assert_eq!(s.adopt_advice("lan"), Some(false));
        s.advise(Some("lan".into()));
        assert_eq!(s.status(Some(DirectMode::Lan), now).reason, None);
        assert!(s.status(Some(DirectMode::Lan), now).relay_only);
        // TS-3: a lease opens the code join rendezvous only, never a LAN listener.
        assert!(s.lease("dialog", now));
        assert_eq!(s.desired(Some(DirectMode::Lan), now), Some(DirectMode::Off));
        assert_eq!(s.desired(Some(DirectMode::Off), now), Some(DirectMode::Off));
        let st = s.status(Some(DirectMode::Off), now);
        assert!(st.leased && !st.enabled && st.relay_only, "{st:?}");
    }

    #[test]
    fn the_rendezvous_follows_the_leases() {
        use RendezvousStep::{Close, Keep, Open};
        let now = Instant::now();
        assert_eq!(rendezvous_step(false, None, now), Keep);
        assert_eq!(rendezvous_step(true, None, now), Open);
        assert_eq!(
            rendezvous_step(true, Some(now), now + Duration::from_secs(5)),
            Keep
        );
        assert_eq!(
            rendezvous_step(true, Some(now), now + RENDEZVOUS_REFRESH),
            Open,
            "renewed well inside Pen's ten minutes"
        );
        assert_eq!(rendezvous_step(false, Some(now), now), Close);
        // The switch keeps when it last sent: one open per lease, renewals, one close after the last lease.
        let s = LanSwitch::new(true);
        assert_eq!(s.rendezvous_due(now), Keep);
        s.lease("dialog", now);
        assert_eq!(s.rendezvous_due(now), Open);
        assert_eq!(s.rendezvous_due(now + Duration::from_secs(1)), Keep);
        assert_eq!(s.rendezvous_due(now + RENDEZVOUS_REFRESH), Open);
        s.release("dialog");
        assert_eq!(s.rendezvous_due(now + RENDEZVOUS_REFRESH), Close);
        assert_eq!(s.rendezvous_due(now + RENDEZVOUS_REFRESH), Keep);
    }

    #[test]
    fn tailnet_mode_starts_and_shows_tailnet() {
        let now = Instant::now();
        let s = LanSwitch::new(false);
        assert_eq!(
            s.desired(Some(DirectMode::Tailnet), now),
            Some(DirectMode::Tailnet)
        );
        assert_eq!(
            s.spawn_value(Some(DirectMode::Tailnet), now, Some("0.0.0.0:9")),
            "tailnet",
            "tailnet never takes an inherited wildcard address"
        );
        assert_eq!(
            s.spawn_value(Some(DirectMode::Lan), now, Some("tailnet")),
            "lan",
            "an inherited tailnet keyword is no custom address"
        );
        let st = s.status(Some(DirectMode::Tailnet), now);
        assert!(st.enabled);
        assert_eq!(st.mode, Some(DirectMode::Tailnet));
        assert_eq!(
            st.setting,
            Some(false),
            "the v1.12 switch reads off for tailnet"
        );
        s.advise(Some("lan".into()));
        assert_eq!(
            s.status(Some(DirectMode::Tailnet), now).reason.as_deref(),
            Some(REASON_RELAYLESS),
            "turning tailnet off would disconnect a relayless fleet too"
        );
        assert!(s.lease("dialog", now));
        assert_eq!(
            s.desired(Some(DirectMode::Tailnet), now),
            Some(DirectMode::Lan),
            "an Add a machine lease opens lan for code join"
        );
        s.report(Some("off".into()), None, Some(DirectMode::Off));
        assert_eq!(s.direct_mode(), Some(DirectMode::Off));
        let win = LanSwitch::new(true);
        assert_eq!(
            win.desired(Some(DirectMode::Tailnet), now),
            Some(DirectMode::Tailnet),
            "Windows tailnet runs behind tailscale serve (TS-3)"
        );
        assert_eq!(
            win.status(Some(DirectMode::Tailnet), now).mode,
            Some(DirectMode::Tailnet)
        );
        assert_eq!(
            win.spawn_value(Some(DirectMode::Tailnet), now, None),
            "tailnet"
        );
        assert!(win.lease("dialog", now));
        assert_eq!(
            win.desired(Some(DirectMode::Tailnet), now),
            Some(DirectMode::Tailnet),
            "a Windows lease never opens lan"
        );
    }

    #[test]
    fn advice_lan_keeps_it_on_and_the_reason_follows_the_current_advice() {
        let now = Instant::now();
        let s = LanSwitch::new(false);
        assert_eq!(s.adopt_advice("lan"), Some(true));
        assert_eq!(
            s.status(Some(DirectMode::Lan), now).reason,
            None,
            "adopting stores nothing here"
        );
        s.advise(Some("lan".into()));
        assert_eq!(
            s.status(Some(DirectMode::Lan), now).reason.as_deref(),
            Some(REASON_RELAYLESS)
        );
        assert_eq!(
            s.status(Some(DirectMode::Off), now).reason,
            None,
            "the reason goes once the person turns it off"
        );
        s.advise(Some("off".into()));
        assert_eq!(
            s.status(Some(DirectMode::Lan), now).reason,
            None,
            "a run with a usable relay shows no reason"
        );
        assert_eq!(s.adopt_advice("off"), Some(false));
        assert_eq!(s.adopt_advice("later"), None);
    }

    #[test]
    fn reports_wake_subscribers_only_on_change() {
        let s = LanSwitch::new(false);
        let rx = s.subscribe();
        s.report(Some("off".into()), None, None);
        assert!(rx.has_changed().unwrap());
        let mut rx = s.subscribe();
        rx.borrow_and_update();
        s.report(Some("off".into()), None, None);
        assert!(!rx.has_changed().unwrap());
    }
}

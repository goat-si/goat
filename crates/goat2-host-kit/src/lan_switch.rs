//! Connections on this network (docs/design/pen-lan-off.md, owner decision 2026-12-07): what the host wants Pen's
//! direct LAN listener to do, from the person's setting, an open Add a machine dialog (a lease) and the platform.
//! Pure state; the Pen service applies it with op `direct.set` and adopts Pen's one-time advice (rule 5).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use goat2_contracts::LanConnectionsStatus;
use tokio::sync::watch;

/// Whether the host drives Pen's switch yet: the split-feature switch (docs/lanes/PART1.md), on with the web half
/// (Settings › Machines switch, Add a machine lease, code-join discovery). goat2-host pen_lan::LIVE follows it.
pub const HOST_DRIVES_SWITCH: bool = false;

/// How long a lease holds without renewal: a crashed window cannot leave the listener open (rule 4 B).
pub const LEASE_TTL: Duration = Duration::from_secs(10 * 60);

/// The reason shown when the first start kept connections on (rule 5).
pub const REASON_RELAYLESS: &str = "relayless";

/// Windows is relay only (rule 3): no listener beyond loopback and no LAN discovery.
pub fn relay_only() -> bool {
    cfg!(windows)
}

#[derive(Default)]
struct Inner {
    leases: HashMap<String, Instant>,
    direct: Option<String>,
    direct_error: Option<String>,
    reason: Option<String>,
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

    /// Takes or renews lease id until now + LEASE_TTL; false on a relay-only host, which takes none.
    pub fn lease(&self, id: &str, now: Instant) -> bool {
        if self.relay_only {
            return false;
        }
        self.inner
            .lock()
            .unwrap()
            .leases
            .insert(id.to_owned(), now + LEASE_TTL);
        self.bump();
        true
    }

    /// Ends lease id (the dialog closed).
    pub fn release(&self, id: &str) {
        if self.inner.lock().unwrap().leases.remove(id).is_some() {
            self.bump();
        }
    }

    /// Whether any lease is live at now; expired ones are dropped.
    pub fn lease_active(&self, now: Instant) -> bool {
        let mut inner = self.inner.lock().unwrap();
        inner.leases.retain(|_, until| *until > now);
        !inner.leases.is_empty()
    }

    /// The earliest lease expiry, so the service wakes to drop it.
    pub fn next_expiry(&self) -> Option<Instant> {
        self.inner.lock().unwrap().leases.values().min().copied()
    }

    /// Pen's last answer about its listener.
    pub fn report(&self, direct: Option<String>, direct_error: Option<String>) {
        let mut inner = self.inner.lock().unwrap();
        if inner.direct != direct || inner.direct_error != direct_error {
            inner.direct = direct;
            inner.direct_error = direct_error;
            drop(inner);
            self.bump();
        }
    }

    /// Pen's last reported listener state ("off", "failed" or its address), None before a v1.12 Pen reports.
    pub fn direct(&self) -> Option<String> {
        self.inner.lock().unwrap().direct.clone()
    }

    /// Why migration kept connections on (REASON_RELAYLESS), shown until the person changes the setting.
    pub fn set_reason(&self, reason: Option<&str>) {
        let mut inner = self.inner.lock().unwrap();
        let reason = reason.map(str::to_owned);
        if inner.reason != reason {
            inner.reason = reason;
            drop(inner);
            self.bump();
        }
    }

    /// What Pen's listener should be: None while the setting is undecided and no lease asks (Pen keeps what it started
    /// with until its advice decides, rule 5); off on a relay-only host; on while a lease is live; else the setting.
    pub fn desired(&self, setting: Option<bool>, now: Instant) -> Option<bool> {
        if self.relay_only {
            return Some(false);
        }
        if self.lease_active(now) {
            return Some(true);
        }
        setting
    }

    /// The value the host passes in GOAT2_PEN_DIRECT when it starts Pen: "lan" while undecided (Pen listens as before
    /// the update until its advice decides), else the desired state.
    pub fn spawn_value(&self, setting: Option<bool>, now: Instant) -> &'static str {
        match self.desired(setting, now) {
            Some(false) => "off",
            Some(true) | None => "lan",
        }
    }

    /// The setting migration stores from Pen's advice (rule 5): Windows is always off; "lan" keeps it on with the
    /// relayless reason. None for an unknown advice.
    pub fn adopt_advice(&self, advice: &str) -> Option<bool> {
        if self.relay_only {
            return Some(false);
        }
        match advice {
            "lan" => {
                self.set_reason(Some(REASON_RELAYLESS));
                Some(true)
            }
            "off" => Some(false),
            _ => None,
        }
    }

    /// host_status.lanConnections.
    pub fn status(&self, setting: Option<bool>, now: Instant) -> LanConnectionsStatus {
        let enabled = self.desired(setting, now).unwrap_or(true);
        let inner = self.inner.lock().unwrap();
        LanConnectionsStatus {
            enabled,
            reason: if setting == Some(true) {
                inner.reason.clone()
            } else {
                None
            },
            relay_only: self.relay_only,
            direct: inner.direct.clone(),
            direct_error: inner.direct_error.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desired_follows_platform_lease_and_setting() {
        let now = Instant::now();
        let s = LanSwitch::new(false);
        assert_eq!(
            s.desired(None, now),
            None,
            "undecided leaves Pen as it started"
        );
        assert_eq!(s.spawn_value(None, now), "lan");
        assert_eq!(s.desired(Some(false), now), Some(false));
        assert_eq!(s.spawn_value(Some(false), now), "off");
        assert!(s.lease("dialog-1", now));
        assert_eq!(
            s.desired(Some(false), now),
            Some(true),
            "an open Add a machine dialog opens it"
        );
        assert_eq!(
            s.desired(Some(false), now + LEASE_TTL),
            Some(false),
            "an unrenewed lease ends"
        );
        assert!(s.lease("dialog-1", now));
        s.release("dialog-1");
        assert_eq!(s.desired(Some(false), now), Some(false));
    }

    #[test]
    fn windows_is_relay_only() {
        let now = Instant::now();
        let s = LanSwitch::new(true);
        assert!(!s.lease("dialog", now));
        assert_eq!(s.desired(Some(true), now), Some(false));
        assert_eq!(s.spawn_value(None, now), "off");
        assert_eq!(s.adopt_advice("lan"), Some(false));
        assert!(s.status(Some(true), now).relay_only);
    }

    #[test]
    fn advice_lan_keeps_it_on_with_the_relayless_reason() {
        let now = Instant::now();
        let s = LanSwitch::new(false);
        assert_eq!(s.adopt_advice("lan"), Some(true));
        assert_eq!(
            s.status(Some(true), now).reason.as_deref(),
            Some(REASON_RELAYLESS)
        );
        assert_eq!(
            s.status(Some(false), now).reason,
            None,
            "the reason goes once the person turns it off"
        );
        assert_eq!(s.adopt_advice("off"), Some(false));
        assert_eq!(s.adopt_advice("later"), None);
    }

    #[test]
    fn reports_wake_subscribers_only_on_change() {
        let s = LanSwitch::new(false);
        let rx = s.subscribe();
        s.report(Some("off".into()), None);
        assert!(rx.has_changed().unwrap());
        let mut rx = s.subscribe();
        rx.borrow_and_update();
        s.report(Some("off".into()), None);
        assert!(!rx.has_changed().unwrap());
    }
}

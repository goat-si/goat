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
pub const HOST_DRIVES_SWITCH: bool = true;

/// How long a lease holds without renewal: a crashed window cannot leave the listener open (rule 4 B).
pub const LEASE_TTL: Duration = Duration::from_secs(10 * 60);

/// The reason shown while connections are on and Pen's advice for this run is "lan" (rule 5): no usable relay, and
/// other machines or phones reach this one directly, so turning it off would disconnect them.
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
    advice: Option<String>,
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

    /// Whether any lease is live at now; expired ones are dropped, and dropping one wakes subscribers (host_status).
    pub fn lease_active(&self, now: Instant) -> bool {
        let mut inner = self.inner.lock().unwrap();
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

    /// Pen's advice for this run ("off" or "lan"), None while undecided or from a Pen older than v1.12. The status
    /// derives its reason from it, so nothing about the reason is stored and it stays true across restarts and later
    /// changes (slice 2a review r1).
    pub fn advise(&self, advice: Option<String>) {
        let mut inner = self.inner.lock().unwrap();
        if inner.advice != advice {
            inner.advice = advice;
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

    /// The value the host passes in GOAT2_PEN_DIRECT when it starts Pen, given the value the host itself inherited
    /// (inherited): "off" when the switch wants it off; while undecided, which only an existing node migrating on its
    /// first start after the update is (a fresh install is settled off before its first Pen starts, goat2-host
    /// pen_lan::LanParts::settle_fresh_install), the inherited value when one is set and "lan" otherwise, so a relayless
    /// fleet or a phone paired directly keeps working until Pen's advice decides (rule 5; slice 2b review r2); when on,
    /// an inherited custom address (an operator's choice) and "lan" otherwise.
    pub fn spawn_value(
        &self,
        setting: Option<bool>,
        now: Instant,
        inherited: Option<&str>,
    ) -> String {
        let inherited = inherited.map(str::trim).filter(|v| !v.is_empty());
        match self.desired(setting, now) {
            Some(false) => "off".to_owned(),
            None => inherited.unwrap_or("lan").to_owned(),
            Some(true) => match inherited {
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
    pub fn status(&self, setting: Option<bool>, now: Instant) -> LanConnectionsStatus {
        let leased = !self.relay_only && self.lease_active(now);
        let desired = self.desired(setting, now);
        let inner = self.inner.lock().unwrap();
        // Undecided: what Pen reports (an operator's inherited value may have it listening).
        let enabled = desired.unwrap_or_else(|| {
            inner
                .direct
                .as_deref()
                .is_some_and(|d| d != "off" && d != "failed")
        });
        LanConnectionsStatus {
            enabled,
            setting: if self.relay_only {
                Some(false)
            } else {
                setting
            },
            leased,
            reason: (setting == Some(true)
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
        "lan" | "on" | "off" | "none" | "false" | "0"
    )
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
        assert_eq!(s.desired(Some(false), now), Some(false));
        assert_eq!(s.spawn_value(Some(false), now, None), "off");
        assert_eq!(
            s.spawn_value(Some(false), now, Some("0.0.0.0:9")),
            "off",
            "off wins over an inherited address"
        );
        assert_eq!(s.spawn_value(Some(true), now, Some("off")), "lan");
        assert_eq!(
            s.spawn_value(Some(true), now, Some(" 127.0.0.1:9 ")),
            "127.0.0.1:9",
            "on keeps an operator's address"
        );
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
        assert_eq!(s.spawn_value(None, now, Some("lan")), "off");
        assert_eq!(s.adopt_advice("lan"), Some(false));
        s.advise(Some("lan".into()));
        assert_eq!(s.status(Some(true), now).reason, None);
        assert!(s.status(Some(true), now).relay_only);
    }

    #[test]
    fn advice_lan_keeps_it_on_and_the_reason_follows_the_current_advice() {
        let now = Instant::now();
        let s = LanSwitch::new(false);
        assert_eq!(s.adopt_advice("lan"), Some(true));
        assert_eq!(
            s.status(Some(true), now).reason,
            None,
            "adopting stores nothing here"
        );
        s.advise(Some("lan".into()));
        assert_eq!(
            s.status(Some(true), now).reason.as_deref(),
            Some(REASON_RELAYLESS)
        );
        assert_eq!(
            s.status(Some(false), now).reason,
            None,
            "the reason goes once the person turns it off"
        );
        s.advise(Some("off".into()));
        assert_eq!(
            s.status(Some(true), now).reason,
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
        s.report(Some("off".into()), None);
        assert!(rx.has_changed().unwrap());
        let mut rx = s.subscribe();
        rx.borrow_and_update();
        s.report(Some("off".into()), None);
        assert!(!rx.has_changed().unwrap());
    }
}

//! Connections on this network, the host side of Pen's switch (docs/design/pen-lan-off.md): the GOAT2_PEN_DIRECT a
//! started Pen gets, the one-time adoption of Pen's advice (rule 5), and keeping Pen's listener where the switch wants
//! it with op direct.set.

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::DirectMode;
use goat2_host_kit::lan_switch::LanSwitch;
use goat2_host_kit::settings::SettingsStore;
use goat2_mesh::pen::{PenChannel, PenNode, Snapshot, set_direct};

/// The split-feature switch (docs/lanes/PART1.md "Split features ship behind a switch"): the host drives Pen's switch
/// only once the web half (Settings › Machines switch, Add a machine lease, code-join discovery) lands with it. Until
/// then the host leaves GOAT2_PEN_DIRECT as it inherited it (Pen's own default, an operator's off or address; Windows
/// stays relay only in Pen itself), stores no advice and shows no switch.
pub const LIVE: bool = goat2_host_kit::lan_switch::HOST_DRIVES_SWITCH;

/// How long to wait after a direct.set that failed (an older Pen without the op, a busy socket).
const RETRY_AFTER_ERROR: Duration = Duration::from_secs(30);
/// Wake at least this often to drop expired leases.
const IDLE_WAKE: Duration = Duration::from_secs(60);

/// What the Pen service needs to drive the switch.
#[derive(Clone)]
pub struct LanParts {
    pub switch: Arc<LanSwitch>,
    pub settings: Arc<SettingsStore>,
}

impl LanParts {
    /// The variable and value for a Pen this host starts, read at each start so a restart follows the setting and
    /// any open lease (slice 2a review r1).
    pub fn spawn_env(&self, channel: PenChannel) -> (String, String) {
        let key = channel.direct_env();
        let inherited = std::env::var(key).ok();
        let value = self.switch.spawn_value(
            self.settings.get().direct_mode_setting(),
            Instant::now(),
            inherited.as_deref(),
        );
        (key.to_owned(), value)
    }

    /// At the start of a host run, before any Pen starts: with the setting undecided, a machine whose Pen node does not
    /// exist yet (pen_initialized false: no channel record in its folder) is a fresh install with nothing to migrate, so
    /// the setting is stored off now and its first Pen never listens before the person turns it on. An existing node
    /// stays undecided and starts as before until Pen's advice decides (rule 5): a relayless fleet or a phone paired
    /// directly keeps working through the migration (slice 2b review r2). Stored, so a later restart of a fresh install
    /// never looks like a migration. True when it stored off.
    pub fn settle_fresh_install(&self, pen_initialized: bool) -> bool {
        if pen_initialized || self.settings.get().direct_mode_setting().is_some() {
            return false;
        }
        let stored = self.settings.update(|s| {
            if s.direct_mode_setting().is_none() {
                s.lan_connections = Some(false);
            }
        });
        match stored {
            Ok(_) => true,
            Err(err) => {
                tracing::warn!(%err, "could not store connections on this network off for a fresh install");
                false
            }
        }
    }

    /// One snapshot: Pen's listener state, and while the setting is undecided its advice, stored once (rule 5). A Pen
    /// without the fields (older than v1.12) changes nothing.
    pub fn observe(&self, snapshot: &Snapshot) {
        if snapshot.direct.is_some() {
            self.switch.report(
                snapshot.direct.clone(),
                snapshot.direct_error.clone(),
                snapshot.direct_mode,
            );
        }
        self.switch.advise(snapshot.lan_advice.clone());
        if self.settings.get().direct_mode_setting().is_some() {
            return;
        }
        let decided = if self.switch.is_relay_only() {
            Some(false)
        } else {
            snapshot
                .lan_advice
                .as_deref()
                .and_then(|a| self.switch.adopt_advice(a))
        };
        if let Some(on) = decided {
            let stored = self.settings.update(|s| {
                if s.direct_mode_setting().is_none() {
                    s.lan_connections = Some(on);
                }
            });
            if let Err(err) = stored {
                tracing::warn!(%err, "could not store the connections-on-this-network decision");
            }
        }
    }
}

/// Whether Pen's listeners differ from want. A Pen v1.16 reports its mode (have_mode), and only a different mode is
/// sent again: a tailnet mode with no Tailscale address yet, or a failed open, is Pen's to retry (its tailnet watcher)
/// or waits for a change, so a taken port does not spin. An older Pen reports its listener only (have: "off",
/// "failed" or its address): it knows lan and off, and tailnet is off for it.
fn needs_set(want: DirectMode, have: &str, have_mode: Option<DirectMode>) -> bool {
    if let Some(mode) = have_mode {
        return mode != want;
    }
    let want = want == DirectMode::Lan;
    let open = have != "off" && have != "failed";
    want != open && !(want && have == "failed")
}

/// Keeps Pen's listener where the switch wants it for one run of the Pen service; ends when its task is aborted.
pub async fn reconcile(node: PenNode, lan: LanParts) {
    let mut settings = lan.settings.watch();
    let mut changes = lan.switch.subscribe();
    loop {
        let setting = settings.borrow_and_update().direct_mode_setting();
        changes.borrow_and_update();
        let want = lan.switch.desired(setting, Instant::now());
        let mut wait = IDLE_WAKE;
        if let (Some(want), Some(have)) = (want, lan.switch.direct())
            && needs_set(want, &have, lan.switch.direct_mode())
        {
            match set_direct(&node, want).await {
                Ok(answer) => lan.switch.report(Some(answer.direct), None, answer.mode),
                Err(err) => {
                    tracing::debug!(%err, want = want.as_str(), "direct.set failed; retrying later");
                    wait = RETRY_AFTER_ERROR;
                }
            }
        }
        if let Some(expiry) = lan.switch.next_expiry() {
            wait = wait
                .min(expiry.saturating_duration_since(Instant::now()) + Duration::from_millis(10));
        }
        tokio::select! {
            r = settings.changed() => if r.is_err() { return },
            r = changes.changed() => if r.is_err() { return },
            () = tokio::time::sleep(wait) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(relay_only: bool) -> (tempfile::TempDir, LanParts) {
        let dir = tempfile::tempdir().unwrap();
        let settings = Arc::new(SettingsStore::open(dir.path()));
        (
            dir,
            LanParts {
                switch: Arc::new(LanSwitch::new(relay_only)),
                settings,
            },
        )
    }

    fn snapshot(direct: Option<&str>, advice: Option<&str>) -> Snapshot {
        Snapshot {
            generation: 1,
            mesh: "m".into(),
            self_id: "s".into(),
            members: Vec::new(),
            revoked: Vec::new(),
            relays: Vec::new(),
            direct: direct.map(str::to_owned),
            direct_error: None,
            direct_mode: None,
            lan_advice: advice.map(str::to_owned),
        }
    }

    // Slice 2b review r2: a fresh install (no Pen node yet at host start) is settled off before its first Pen starts;
    // an existing node stays undecided for the migration; a decided setting is never touched; the stored off holds
    // across a restart that finds the node initialized.
    #[test]
    fn a_fresh_install_is_settled_off_and_an_existing_node_migrates() {
        let (_dir, fresh) = parts(false);
        assert!(fresh.settle_fresh_install(false));
        assert_eq!(fresh.settings.get().lan_connections, Some(false));
        assert_eq!(
            fresh.spawn_env(PenChannel::Release),
            ("GOAT2_PEN_DIRECT".into(), "off".into()),
            "its first Pen never listens"
        );
        assert!(
            !fresh.settle_fresh_install(true),
            "a later run with the node initialized changes nothing"
        );
        assert_eq!(fresh.settings.get().lan_connections, Some(false));

        let (_dir, existing) = parts(false);
        assert!(!existing.settle_fresh_install(true));
        assert_eq!(
            existing.settings.get().lan_connections,
            None,
            "left to Pen's advice"
        );

        let (_dir, chosen) = parts(false);
        chosen
            .settings
            .update(|s| s.lan_connections = Some(true))
            .unwrap();
        assert!(!chosen.settle_fresh_install(false));
        assert_eq!(
            chosen.settings.get().lan_connections,
            Some(true),
            "never over a person's choice"
        );
    }

    #[test]
    fn pens_advice_is_stored_once_and_never_over_a_persons_choice() {
        let (_dir, lan) = parts(false);
        lan.observe(&snapshot(Some(":47021"), None));
        assert_eq!(
            lan.settings.get().lan_connections,
            None,
            "undecided until Pen advises"
        );
        assert_eq!(
            lan.spawn_env(PenChannel::Release),
            ("GOAT2_PEN_DIRECT".into(), "lan".into()),
            "an existing node migrating listens as before until the advice decides"
        );
        lan.observe(&snapshot(Some(":47021"), Some("lan")));
        assert_eq!(lan.settings.get().lan_connections, Some(true));
        assert_eq!(
            lan.switch
                .status(Some(DirectMode::Lan), Instant::now())
                .reason
                .as_deref(),
            Some("relayless")
        );
        lan.settings
            .update(|s| s.lan_connections = Some(false))
            .unwrap();
        lan.observe(&snapshot(Some("off"), Some("lan")));
        assert_eq!(
            lan.settings.get().lan_connections,
            Some(false),
            "a later advice never overrides the person"
        );
        assert_eq!(
            lan.spawn_env(PenChannel::Dev),
            ("GOAT2_DEV_PEN_DIRECT".into(), "off".into())
        );
    }

    #[test]
    fn an_older_pen_changes_nothing_and_windows_decides_off() {
        let (_dir, lan) = parts(false);
        lan.observe(&snapshot(None, None));
        assert_eq!(lan.settings.get().lan_connections, None);
        assert_eq!(lan.switch.direct(), None);
        let (_dir, win) = parts(true);
        win.observe(&snapshot(None, None));
        assert_eq!(win.settings.get().lan_connections, Some(false));
    }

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

    // A person's tailnet mode starts Pen with GOAT2_PEN_DIRECT=tailnet and counts as decided: Pen's advice never
    // replaces it.
    #[test]
    fn a_tailnet_setting_starts_pen_in_tailnet_mode() {
        let (_dir, lan) = parts(false);
        lan.settings
            .update(|s| s.set_direct_mode(DirectMode::Tailnet))
            .unwrap();
        assert_eq!(
            lan.spawn_env(PenChannel::Release),
            ("GOAT2_PEN_DIRECT".into(), "tailnet".into())
        );
        lan.observe(&snapshot(Some("100.101.1.2:47021"), Some("lan")));
        let s = lan.settings.get();
        assert_eq!(s.direct_mode_setting(), Some(DirectMode::Tailnet));
        assert_eq!(s.lan_connections, Some(false));
        assert!(!lan.settle_fresh_install(false));
    }
}

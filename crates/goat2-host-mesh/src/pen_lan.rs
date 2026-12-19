//! Connections on this network, the host side of Pen's switch (docs/design/pen-lan-off.md): the GOAT2_PEN_DIRECT a
//! started Pen gets, the one-time adoption of Pen's advice (rule 5), and keeping Pen's listener where the switch wants
//! it with op direct.set.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::code_join::keep_rendezvous;
use goat2_contracts::DirectMode;
use goat2_host_kit::lan_switch::{BindRetry, BindStep, LanSwitch, needs_set};
use goat2_host_kit::settings::SettingsStore;
use goat2_mesh::pen::{DirectSetAnswer, PenChannel, PenNode, Snapshot, set_direct};

/// The split-feature switch (docs/lanes/PART1.md "Split features ship behind a switch"): the host drives Pen's switch
/// only once the web half (Settings › Machines switch, Add a machine lease, code-join discovery) lands with it. Until
/// then the host leaves GOAT2_PEN_DIRECT as it inherited it (Pen's own default, an operator's off or address; Windows
/// stays relay only in Pen itself), stores no advice and shows no switch.
pub const LIVE: bool = goat2_host_kit::lan_switch::HOST_DRIVES_SWITCH;

/// `host_status.lanConnections`: the switch's state for the person's setting, shown once the host drives Pen's switch
/// (the split-feature switch, with the web half). Moved from goat2-host-core's WsHost (Phase 4a-1, host-core lines).
pub fn host_status(
    switch: &LanSwitch,
    settings: &goat2_contracts::HostSettings,
) -> Option<goat2_contracts::LanConnectionsStatus> {
    LIVE.then(|| switch.status(settings.direct_mode_setting(), Instant::now()))
}

/// What wakes `host_status` when the switch changes (none until the host drives it).
pub fn host_watch(switch: &LanSwitch) -> Option<tokio::sync::watch::Receiver<u64>> {
    LIVE.then(|| switch.subscribe())
}

/// The wait after a direct.set that failed (an older Pen without the op, a busy socket): the first, doubling up to
/// RETRY_AFTER_ERROR while it keeps failing.
const ERROR_FIRST: Duration = Duration::from_secs(1);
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

/// Keeps Pen's listener where the switch wants it for one run of the Pen service; ends when its task is aborted.
pub async fn reconcile(node: PenNode, lan: LanParts) {
    reconcile_with(&node, &lan).await
}

/// Held by one run of the Pen service: when the run ends the switch forgets what that run's Pen reported, so the next
/// run (or host_status meanwhile) never shows a dead node's listener, failure or advice.
pub struct ForgetPenOnDrop(pub LanParts);

impl Drop for ForgetPenOnDrop {
    fn drop(&mut self) {
        self.0.switch.forget_pen();
    }
}

/// What reconcile asks of the node; tests stand in for it.
pub trait LanNode: Sync {
    /// Op direct.set.
    fn set_direct(
        &self,
        want: DirectMode,
    ) -> impl std::future::Future<Output = Result<DirectSetAnswer, String>> + Send;
    /// One step of the code join rendezvous (crate::code_join::keep_rendezvous); the wait before the next.
    fn keep_rendezvous(
        &self,
        switch: &LanSwitch,
    ) -> impl std::future::Future<Output = Duration> + Send;
}

impl LanNode for PenNode {
    async fn set_direct(&self, want: DirectMode) -> Result<DirectSetAnswer, String> {
        set_direct(self, want).await.map_err(|e| e.to_string())
    }

    async fn keep_rendezvous(&self, switch: &LanSwitch) -> Duration {
        keep_rendezvous(self, switch).await
    }
}

/// The listener and the code join rendezvous run side by side: a direct.set that waits out its deadline never holds up
/// the rendezvous an open Add a machine dialog needs, and the other way round.
pub async fn reconcile_with<N: LanNode>(node: &N, lan: &LanParts) {
    tokio::select! {
        () = keep_direct(node, lan) => {}
        () = keep_code_join(node, lan) => {}
    }
}

/// When the earliest lease expires, as a tokio deadline (std and tokio clocks differ under paused test time).
fn lease_expiry(lan: &LanParts) -> Option<tokio::time::Instant> {
    lan.switch.next_expiry().map(|exp| {
        tokio::time::Instant::now()
            + exp.saturating_duration_since(Instant::now())
            + Duration::from_millis(10)
    })
}

/// Keeps Pen's listener where the switch wants it: direct.set when the mode differs (needs_set), and again with
/// backoff when a lan listener failed to open (BindRetry), so a port taken for a moment does not leave connections on
/// this network off until the next restart.
async fn keep_direct<N: LanNode>(node: &N, lan: &LanParts) {
    let mut settings = lan.settings.watch();
    let mut changes = lan.switch.subscribe();
    let mut bind = BindRetry::default();
    let mut error_wait = Duration::ZERO;
    loop {
        let setting = settings.borrow_and_update().direct_mode_setting();
        changes.borrow_and_update();
        let want = lan.switch.desired(setting, Instant::now());
        let mut wake = tokio::time::Instant::now() + IDLE_WAKE;
        if let (Some(want), Some(have)) = (want, lan.switch.direct()) {
            let retry = bind.step(want, &have, tokio::time::Instant::now());
            if needs_set(want, &have, lan.switch.direct_mode()) || retry == BindStep::Send {
                match node.set_direct(want).await {
                    Ok(a) => {
                        error_wait = Duration::ZERO;
                        // a lan listener that failed again gets its next retry scheduled from now
                        if let BindStep::WaitUntil(at) =
                            bind.step(want, &a.direct, tokio::time::Instant::now())
                        {
                            wake = wake.min(at);
                        }
                        lan.switch.report(Some(a.direct), a.direct_error, a.mode);
                    }
                    Err(err) => {
                        error_wait = (error_wait * 2).clamp(ERROR_FIRST, RETRY_AFTER_ERROR);
                        tracing::debug!(%err, want = want.as_str(), wait_ms = error_wait.as_millis() as u64, "direct.set failed; retrying later");
                        wake = wake.min(tokio::time::Instant::now() + error_wait);
                    }
                }
            } else if let BindStep::WaitUntil(at) = retry {
                wake = wake.min(at);
            }
        }
        if let Some(exp) = lease_expiry(lan) {
            wake = wake.min(exp);
        }
        tokio::select! {
            r = settings.changed() => if r.is_err() { return },
            r = changes.changed() => if r.is_err() { return },
            () = tokio::time::sleep_until(wake) => {}
        }
    }
}

/// Opens, renews and closes the code join rendezvous as the leases come and go (keep_rendezvous).
async fn keep_code_join<N: LanNode>(node: &N, lan: &LanParts) {
    let mut changes = lan.switch.subscribe();
    loop {
        changes.borrow_and_update();
        let mut wake =
            tokio::time::Instant::now() + node.keep_rendezvous(&lan.switch).await.min(IDLE_WAKE);
        if let Some(exp) = lease_expiry(lan) {
            wake = wake.min(exp);
        }
        tokio::select! {
            r = changes.changed() => if r.is_err() { return },
            () = tokio::time::sleep_until(wake) => {}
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

    /// A stand-in node: answers direct.set from a script, or never (hang); counts rendezvous steps.
    #[derive(Default)]
    struct FakeNode {
        answers: std::sync::Mutex<std::collections::VecDeque<Result<DirectSetAnswer, String>>>,
        sets: std::sync::Mutex<Vec<(DirectMode, tokio::time::Instant)>>,
        hang: bool,
        rendezvous: std::sync::atomic::AtomicUsize,
    }

    impl FakeNode {
        fn answering(answers: Vec<Result<DirectSetAnswer, String>>) -> Self {
            Self {
                answers: std::sync::Mutex::new(answers.into()),
                ..Self::default()
            }
        }

        fn sets(&self) -> Vec<(DirectMode, tokio::time::Instant)> {
            self.sets.lock().unwrap().clone()
        }
    }

    impl LanNode for FakeNode {
        async fn set_direct(&self, want: DirectMode) -> Result<DirectSetAnswer, String> {
            self.sets
                .lock()
                .unwrap()
                .push((want, tokio::time::Instant::now()));
            if self.hang {
                std::future::pending::<()>().await;
            }
            let next = self.answers.lock().unwrap().pop_front();
            next.unwrap_or_else(|| Err("no scripted answer".into()))
        }

        async fn keep_rendezvous(&self, _switch: &LanSwitch) -> Duration {
            self.rendezvous
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Duration::MAX
        }
    }

    fn answer(direct: &str, mode: DirectMode) -> Result<DirectSetAnswer, String> {
        Ok(DirectSetAnswer {
            direct: direct.into(),
            direct_error: (direct == "failed").then(|| "address already in use".into()),
            mode: Some(mode),
        })
    }

    /// Runs reconcile against node until the switch shows direct, or panics after limit (paused time).
    async fn run_until_direct(node: &FakeNode, lan: &LanParts, direct: &str, limit: Duration) {
        let mut changes = lan.switch.subscribe();
        let shown = async {
            while lan.switch.direct().as_deref() != Some(direct) {
                changes.changed().await.unwrap();
            }
        };
        tokio::select! {
            () = reconcile_with(node, lan) => panic!("reconcile ended"),
            r = tokio::time::timeout(limit, shown) => r.unwrap_or_else(|_| {
                panic!("never showed {direct}: sets {:?}, direct {:?}", node.sets().len(), lan.switch.direct())
            }),
        }
    }

    /// Runs reconcile against node for d (paused time).
    async fn run_for(node: &FakeNode, lan: &LanParts, d: Duration) {
        tokio::select! {
            () = reconcile_with(node, lan) => panic!("reconcile ended"),
            () = tokio::time::sleep(d) => {}
        }
    }

    // A lan listener whose open failed (a port briefly taken) is asked again after a growing wait, and the switch
    // shows it once it opens: a transient failure no longer locks connections on this network out until a restart.
    #[tokio::test(start_paused = true)]
    async fn a_failed_lan_listener_is_asked_again_with_backoff_until_it_opens() {
        let (_dir, lan) = parts(false);
        lan.settings
            .update(|s| s.set_direct_mode(DirectMode::Lan))
            .unwrap();
        lan.switch.report(
            Some("failed".into()),
            Some("address already in use".into()),
            Some(DirectMode::Lan),
        );
        let node = FakeNode::answering(vec![
            answer("failed", DirectMode::Lan),
            answer("[::]:47021", DirectMode::Lan),
        ]);
        let start = tokio::time::Instant::now();
        run_until_direct(&node, &lan, "[::]:47021", Duration::from_secs(600)).await;
        let sets = node.sets();
        assert_eq!(sets.len(), 2, "{sets:?}");
        assert!(sets.iter().all(|(m, _)| *m == DirectMode::Lan));
        assert!(sets[0].1 - start >= Duration::from_secs(2), "never at once");
        assert!(sets[1].1 - sets[0].1 > sets[0].1 - start, "the wait grows");
    }

    // A listener that keeps failing is asked a bounded number of times, then waits for a change.
    #[tokio::test(start_paused = true)]
    async fn a_listener_that_keeps_failing_is_asked_a_bounded_number_of_times() {
        let (_dir, lan) = parts(false);
        lan.settings
            .update(|s| s.set_direct_mode(DirectMode::Lan))
            .unwrap();
        lan.switch.report(
            Some("failed".into()),
            Some("address already in use".into()),
            Some(DirectMode::Lan),
        );
        let node =
            FakeNode::answering((0..64).map(|_| answer("failed", DirectMode::Lan)).collect());
        run_for(&node, &lan, Duration::from_secs(4 * 3600)).await;
        let n = node.sets().len();
        assert!(
            (1..=goat2_host_kit::lan_switch::BIND_RETRY_ATTEMPTS as usize).contains(&n),
            "{n} retries"
        );
    }

    // A direct.set that failed (a busy control socket) is tried again after a short wait that doubles, not a flat 30 s.
    #[tokio::test(start_paused = true)]
    async fn a_failed_direct_set_is_retried_with_exponential_backoff() {
        let (_dir, lan) = parts(false);
        lan.settings
            .update(|s| s.set_direct_mode(DirectMode::Lan))
            .unwrap();
        lan.switch
            .report(Some("off".into()), None, Some(DirectMode::Off));
        let node = FakeNode::answering(vec![
            Err("control socket busy".into()),
            Err("control socket busy".into()),
            answer("[::]:47021", DirectMode::Lan),
        ]);
        let start = tokio::time::Instant::now();
        run_until_direct(&node, &lan, "[::]:47021", Duration::from_secs(15)).await;
        let sets = node.sets();
        assert_eq!(sets.len(), 3, "{sets:?}");
        assert!(sets[1].1 > sets[0].1 && sets[2].1 - sets[1].1 > sets[1].1 - sets[0].1);
        assert!(sets[2].1 - start < Duration::from_secs(15));
    }

    // The code join rendezvous for an open Add a machine dialog never waits behind a direct.set that hangs.
    #[tokio::test(start_paused = true)]
    async fn a_stalled_direct_set_never_holds_up_the_code_join_rendezvous() {
        let (_dir, lan) = parts(false);
        lan.switch
            .report(Some("off".into()), None, Some(DirectMode::Off));
        assert!(lan.switch.lease("dialog", Instant::now()));
        let node = FakeNode {
            hang: true,
            ..FakeNode::default()
        };
        run_for(&node, &lan, Duration::from_secs(5)).await;
        assert_eq!(node.sets().len(), 1, "direct.set lan was sent and hangs");
        assert!(
            node.rendezvous.load(std::sync::atomic::Ordering::SeqCst) >= 1,
            "the rendezvous ran beside it"
        );
    }

    // When a Pen service run ends, the switch forgets its Pen's listener, failure, mode and advice: host_status and
    // the next run never read a dead node's "failed".
    #[test]
    fn a_run_that_ends_forgets_what_its_pen_reported() {
        let (_dir, lan) = parts(false);
        let mut s = snapshot(Some("failed"), Some("lan"));
        s.direct_error = Some("address already in use".into());
        s.direct_mode = Some(DirectMode::Lan);
        let run = ForgetPenOnDrop(lan.clone());
        lan.observe(&s);
        let before = lan.switch.status(Some(DirectMode::Lan), Instant::now());
        assert_eq!(before.direct.as_deref(), Some("failed"));
        assert_eq!(before.reason.as_deref(), Some("relayless"));
        drop(run);
        let after = lan.switch.status(Some(DirectMode::Lan), Instant::now());
        assert_eq!(
            (after.direct, after.direct_error, after.reason),
            (None, None, None)
        );
        assert_eq!(lan.switch.direct_mode(), None);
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
                .status(Some(goat2_contracts::DirectMode::Lan), Instant::now())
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

    // A tailnet setting starts Pen with GOAT2_PEN_DIRECT=tailnet and is decided: Pen's advice never replaces it.
    #[test]
    fn a_tailnet_setting_starts_pen_in_tailnet_mode() {
        use goat2_contracts::DirectMode::Tailnet;
        let (_dir, lan) = parts(false);
        lan.settings.update(|s| s.set_direct_mode(Tailnet)).unwrap();
        let want = ("GOAT2_PEN_DIRECT".into(), "tailnet".into());
        assert_eq!(lan.spawn_env(PenChannel::Release), want);
        lan.observe(&snapshot(Some("100.101.1.2:47021"), Some("lan")));
        assert_eq!(lan.settings.get().direct_mode_setting(), Some(Tailnet));
        assert_eq!(lan.settings.get().lan_connections, Some(false));
        assert!(!lan.settle_fresh_install(false));
    }
}

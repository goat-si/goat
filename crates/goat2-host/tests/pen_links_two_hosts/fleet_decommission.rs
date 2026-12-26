//! #4437: the staged machine decommission over Pen 2. Hub A (the fixture's local host) retires peer B (the remote,
//! served by the real peer router): drain -> wait for B's run -> B's own teardown (finalize) -> Pen leave -> forget
//! -> power-off hook. Only the side effects outside both hosts are faked (Pen leave/revoke and the detached
//! finalizer process, [FakeHooks]); every RPC, guard, record and stage runs for real.

use super::*;

use std::sync::Mutex;

use async_trait::async_trait;
use goat2_contracts::{
    LogEvent, MachineDecommissionMode, MachineDecommissionOptions, MachineDecommissionWipe,
    RunFinished, RunOutcome,
};
use goat2_fleet::admission::DrainState;
use goat2_host::control::decommission::{
    DecommissionHooks, DecommissionRequest, ask_peer_to_forget, handle_peer_decommission,
    run_decommission, set_decommission_hooks, store_for_host,
};
use goat2_host::control::machine::{drain_registry_for_host, set_machine_drain};
use goat2_host_peer::rpc::{
    MachineDecommissionStep, MachineDecommissionTargetRequest, MachineDrainAction,
};
use goat2_host_service::decommission::FinalizePlan;

#[path = "fleet_decommission_opencodex.rs"]
mod opencodex;
use opencodex::OcFake;

/// Pen and the finalizer process, faked once for both hosts: B's leave makes A's Pen see it gone.
struct FakeHooks {
    present: AtomicBool,
    /// B stays a member even after it "left" (the hub must revoke it).
    sticky: bool,
    leaves: AtomicUsize,
    revokes: AtomicUsize,
    finalizers: Mutex<Vec<FinalizePlan>>,
    /// The finalizer process cannot start (spawn refused).
    fail_start: AtomicBool,
    /// Hub A's Pen membership: a member that left or was revoked leaves the snapshot, as Pen reports it.
    links: Mutex<Option<Arc<PenLinks>>>,
    /// The OpenCodex cleanup's effects (the machine's Child link, hub A's own OpenCodex) and the order of every effect.
    oc: OcFake,
}

impl FakeHooks {
    fn new(sticky: bool) -> Arc<Self> {
        Arc::new(Self {
            present: AtomicBool::new(true),
            sticky,
            leaves: AtomicUsize::new(0),
            revokes: AtomicUsize::new(0),
            finalizers: Mutex::new(Vec::new()),
            links: Mutex::new(None),
            fail_start: AtomicBool::new(false),
            oc: OcFake::default(),
        })
    }

    fn drop_member(&self) {
        self.present.store(false, Ordering::SeqCst);
        if let Some(links) = self.links.lock().unwrap().as_ref() {
            links.sync(&[member(LOCAL_PEN_NODE, "Local Mac", true)]);
        }
    }
}

#[async_trait]
impl DecommissionHooks for FakeHooks {
    async fn pen_leave(&self, _: &Host) -> Result<(), String> {
        self.oc.event("leave");
        self.leaves.fetch_add(1, Ordering::SeqCst);
        if !self.sticky {
            self.drop_member();
        }
        Ok(())
    }
    fn start_finalizer(&self, plan: &FinalizePlan) -> Result<Value, String> {
        // The real finalizer blocks on its own runtime (Windows: `task::ProcessRunner` starts the scheduled task), which
        // panics on an async worker: the teardown must call it from a blocking thread.
        tokio::runtime::Builder::new_current_thread()
            .build()
            .map_err(|e| e.to_string())?
            .block_on(async {});
        if self.fail_start.load(Ordering::SeqCst) {
            return Err("spawn refused".into());
        }
        self.oc.event("finalizer");
        self.finalizers.lock().unwrap().push(plan.clone());
        Ok(json!({"placement": "fake"}))
    }
    async fn pen_member_present(&self, _: &Host, pen: &str) -> Result<bool, String> {
        assert_eq!(pen, REMOTE_PEN_NODE);
        Ok(self.present.load(Ordering::SeqCst))
    }
    async fn pen_revoke(&self, _: &Host, pen: &str) -> Result<(), String> {
        assert_eq!(pen, REMOTE_PEN_NODE);
        self.oc.event("pen revoke");
        self.revokes.fetch_add(1, Ordering::SeqCst);
        self.drop_member();
        Ok(())
    }
    fn poll_interval(&self) -> Duration {
        Duration::from_millis(50)
    }
    fn pen_leave_wait(&self) -> Duration {
        Duration::from_millis(400)
    }
    fn finalize_delay(&self) -> Duration {
        Duration::from_millis(10)
    }
    fn finalize_wait(&self) -> Duration {
        Duration::from_secs(5)
    }
    fn ack_wait(&self) -> Duration {
        Duration::from_secs(5)
    }
    async fn opencodex_child_link(
        &self,
        host: &Host,
        device_id: &str,
        pen_node_id: &str,
        request: goat2_contracts::opencodex_child_link::OpenCodexChildLinkRequest,
    ) -> goat2_host_ports::control::decommission_opencodex::ChildLinkAnswer {
        self.oc.child(host, device_id, pen_node_id, request).await
    }
    async fn opencodex_home_links(
        &self,
        _: &Host,
    ) -> goat2_host_service::service::opencodex_home_links::HomeLinksRead {
        self.oc.home_links().await
    }
    async fn opencodex_home_revoke(&self, _: &Host, link_id: &str) -> bool {
        self.oc.home_revoke(link_id)
    }
    fn opencodex_budgets(&self) -> (Duration, Duration) {
        self.oc.budgets()
    }
}

/// The fixture with B's drain registry reported and both hosts on `hooks`.
async fn fixture(hooks: &Arc<FakeHooks>, seed_run: bool) -> TwoHostFixture {
    let fx = setup_two_hosts_seeded(
        PenLinksConfig {
            max_work_links: 0,
            ..PenLinksConfig::default()
        },
        seed_run,
    )
    .await;
    fx.remote_access.bind_drain_registry(
        drain_registry_for_host(&fx._remote),
        REMOTE_DEVICE_ID.into(),
    );
    set_decommission_hooks(&fx.local.options().data_dir, hooks.clone());
    set_decommission_hooks(&fx._remote.options().data_dir, hooks.clone());
    *hooks.links.lock().unwrap() = Some(fx.pen_links.clone());
    fx
}

fn options() -> MachineDecommissionOptions {
    MachineDecommissionOptions {
        wipe: MachineDecommissionWipe {
            worktrees: true,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn request(options: MachineDecommissionOptions, confirm: Option<&str>) -> DecommissionRequest {
    DecommissionRequest {
        node_id: REMOTE_DEVICE_ID.into(),
        options,
        dry_run: false,
        confirm: confirm.map(str::to_owned),
        abort: false,
    }
}

fn ok(res: SurfaceResult) -> Value {
    match res {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected ok, got {other:?}"),
    }
}

fn err_reason(res: SurfaceResult) -> String {
    match res {
        SurfaceResult::Error { error } => error.reason,
        other => panic!("expected an error, got {other:?}"),
    }
}

fn stage<'a>(record: &'a Value, name: &str) -> &'a Value {
    record["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["stage"] == name)
        .unwrap_or_else(|| panic!("no {name} in {record}"))
}

/// End B's seeded run, as its engine would.
fn finish_remote_run(fx: &TwoHostFixture) {
    fx._remote
        .store()
        .append(
            &ThreadId::from("remote-thread-1"),
            vec![LogEvent::RunFinished(RunFinished {
                run_id: "run-remote-1".into(),
                outcome: RunOutcome::Completed,
                stopped_by: None,
                reason: None,
                token_usage: None,
                model_unavailable: None,
            })],
        )
        .unwrap();
}

/// Waits (bounded, 10 s) until hub A's record of B reaches `state`.
async fn wait_for_state(fx: &TwoHostFixture, state: &str) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(r) = store_for_host(&fx.local).get(REMOTE_DEVICE_ID) {
            let v = serde_json::to_value(&r).unwrap();
            if v["state"] == state {
                return v;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "never reached {state}: {v}"
            );
        }
        // discipline-allow: test-fixed-sleep bounded poll (10 s) for the hub's own watcher; no deadline is armed on it
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_for_finalizer(hooks: &FakeHooks) -> FinalizePlan {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(p) = hooks.finalizers.lock().unwrap().first().cloned() {
            return p;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "B never started its finalizer"
        );
        // discipline-allow: test-fixed-sleep bounded poll (10 s) for B's detached teardown task
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_dry_run_previews_every_stage_from_the_machine_and_changes_nothing() {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, true).await;
    let mut req = request(options(), None);
    req.dry_run = true;
    let preview = ok(run_decommission(&fx.local, req).await)["record"].clone();
    assert_eq!(preview["state"], "planned", "{preview}");
    assert_eq!(preview["dryRun"], true);
    assert_eq!(
        stage(&preview, "wait_runs")["data"]["activeRuns"],
        1,
        "B's own count: {preview}"
    );
    let wipe = stage(&preview, "uninstall_wipe")["data"]["wipe"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(wipe.len(), 1, "{preview}");
    assert_eq!(wipe[0]["category"], "worktrees");
    assert!(
        wipe[0]["path"].as_str().unwrap().ends_with("worktrees")
            && wipe[0]["path"]
                .as_str()
                .unwrap()
                .starts_with(fx._remote.options().data_dir.to_str().unwrap()),
        "B plans only its own GOAT folders: {wipe:?}"
    );
    assert_eq!(
        stage(&preview, "pen_leave")["data"]["penNodeId"],
        REMOTE_PEN_NODE
    );
    assert_eq!(stage(&preview, "poweroff_hook")["status"], "skipped");
    // Nothing happened anywhere.
    assert!(store_for_host(&fx.local).get(REMOTE_DEVICE_ID).is_none());
    assert_eq!(
        drain_registry_for_host(&fx._remote).state(REMOTE_DEVICE_ID),
        DrainState::Active
    );
    assert_eq!(hooks.leaves.load(Ordering::SeqCst), 0);
    assert!(hooks.finalizers.lock().unwrap().is_empty());
    assert!(fx.pen_links.is_bound_device(REMOTE_DEVICE_ID));
}

#[tokio::test]
async fn a_real_run_needs_confirm_naming_the_machine_and_never_targets_this_machine() {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, false).await;
    for confirm in [None, Some("someone-else"), Some("")] {
        assert_eq!(
            err_reason(run_decommission(&fx.local, request(options(), confirm)).await),
            "confirmation_required"
        );
    }
    let mut own = request(options(), Some(LOCAL_DEVICE_ID));
    own.node_id = LOCAL_DEVICE_ID.into();
    assert_eq!(
        err_reason(run_decommission(&fx.local, own).await),
        "cannot_decommission_self"
    );
    let mut unsafe_opts = options();
    unsafe_opts.wipe.goat_data = true;
    unsafe_opts.leave_mesh = false;
    assert_eq!(
        err_reason(run_decommission(&fx.local, request(unsafe_opts, Some(REMOTE_DEVICE_ID))).await),
        "invalid_options"
    );
    assert!(store_for_host(&fx.local).get(REMOTE_DEVICE_ID).is_none());
    assert_eq!(
        drain_registry_for_host(&fx._remote).state(REMOTE_DEVICE_ID),
        DrainState::Active
    );
    // The machine's name confirms as well as its device id (preview only: it is idle).
    let by_name = ok(run_decommission(&fx.local, request(options(), Some("Remote Box"))).await);
    assert_eq!(by_name["record"]["state"], "done", "{by_name}");
}

#[tokio::test]
async fn it_waits_for_the_last_run_then_tears_down_leaves_and_forgets_on_its_own() {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, true).await;
    let worktree = fx
        ._remote
        .options()
        .data_dir
        .join("worktrees/goat2_lane-1/src");
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(worktree.join("main.rs"), b"fn main() {}").unwrap();
    let started = ok(run_decommission(&fx.local, request(options(), Some(REMOTE_DEVICE_ID))).await)
        ["record"]
        .clone();
    assert_eq!(started["state"], "waiting", "{started}");
    assert_eq!(stage(&started, "drain")["status"], "done");
    assert_eq!(stage(&started, "wait_runs")["status"], "waiting");
    assert_eq!(started["activeRuns"], 1);
    assert!(started["waitDeadlineMs"].as_u64().is_some());
    // B drained itself for the fleet; nothing of its teardown ran.
    assert_eq!(
        drain_registry_for_host(&fx._remote).state(REMOTE_DEVICE_ID),
        DrainState::Draining
    );
    assert!(hooks.finalizers.lock().unwrap().is_empty());
    assert_eq!(hooks.leaves.load(Ordering::SeqCst), 0);

    // A second call with the same options is idempotent: still waiting, drain not run again.
    let again =
        ok(run_decommission(&fx.local, request(options(), Some(REMOTE_DEVICE_ID))).await)["record"]
            .clone();
    assert_eq!(again["state"], "waiting");
    assert_eq!(stage(&again, "drain")["attempts"], 1);
    // Other options never take over a decommission in flight.
    let mut other = options();
    other.mode = MachineDecommissionMode::FailIfBusy;
    assert_eq!(
        err_reason(run_decommission(&fx.local, request(other, Some(REMOTE_DEVICE_ID))).await),
        "options_changed"
    );

    // B's last run ends: hub A's watcher carries on by itself.
    finish_remote_run(&fx);
    let done = wait_for_state(&fx, "done").await;
    for name in [
        "drain",
        "wait_runs",
        "uninstall_wipe",
        "pen_leave",
        "fleet_forget",
    ] {
        assert_eq!(stage(&done, name)["status"], "done", "{name}: {done}");
    }
    assert_eq!(stage(&done, "pen_leave")["reason"], "left");
    let wipe = stage(&done, "uninstall_wipe");
    assert_eq!(wipe["reason"], "handed_off", "{done}");
    assert_eq!(wipe["data"]["phase"], "handed_off");
    assert_eq!(
        wipe["data"]["wiped"][0]["outcome"], "removed",
        "B removed its worktrees itself: {done}"
    );
    assert!(!fx._remote.options().data_dir.join("worktrees").exists());
    let plan = wait_for_finalizer(&hooks).await;
    assert!(plan.uninstall);
    assert_eq!(plan.device_id, REMOTE_DEVICE_ID);
    assert!(
        plan.wipe.is_empty(),
        "only the data folder is left to the finalizer, and it was not asked for"
    );
    let go = plan
        .go_file
        .clone()
        .expect("the finalizer waits for B to leave");
    assert_eq!(
        go.parent(),
        Some(fx._remote.options().data_dir.as_path()),
        "agents see nothing of the data folder"
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !go.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "B never let its finalizer go"
        );
        // discipline-allow: test-fixed-sleep bounded poll (10 s) for B's go file after it left
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let _ = std::fs::remove_file(&go);
    assert_eq!(
        hooks.leaves.load(Ordering::SeqCst),
        1,
        "B left the mesh before its finalizer"
    );
    assert_eq!(hooks.revokes.load(Ordering::SeqCst), 0);
    assert!(
        fx._remote
            .options()
            .data_dir
            .join(goat2_host::control::decommission::FINALIZE_MARKER)
            .exists(),
        "B recorded the teardown it accepted"
    );
    assert_eq!(
        stage(&done, "fleet_forget")["data"]["local"],
        true,
        "{done}"
    );
    assert!(
        !fx.pen_links.is_bound_device(REMOTE_DEVICE_ID),
        "hub A forgot B"
    );
    assert_eq!(done["stages"].as_array().unwrap().len(), 6);
}

#[tokio::test]
async fn fail_if_busy_stops_at_wait_runs_and_a_later_call_resumes_without_redoing_the_drain() {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, true).await;
    let mut opts = options();
    opts.mode = MachineDecommissionMode::FailIfBusy;
    let failed =
        ok(run_decommission(&fx.local, request(opts, Some(REMOTE_DEVICE_ID))).await)["record"]
            .clone();
    assert_eq!(failed["state"], "failed", "{failed}");
    assert_eq!(
        stage(&failed, "wait_runs")["reason"],
        "active_runs_remaining"
    );
    assert!(
        hooks.finalizers.lock().unwrap().is_empty(),
        "nothing destructive while busy"
    );
    finish_remote_run(&fx);
    let done =
        ok(run_decommission(&fx.local, request(opts, Some(REMOTE_DEVICE_ID))).await)["record"]
            .clone();
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(
        stage(&done, "drain")["attempts"],
        1,
        "a finished stage never runs again"
    );
    assert_eq!(stage(&done, "wait_runs")["attempts"], 2);
}

#[tokio::test]
async fn abort_stops_a_waiting_decommission_and_the_machine_stays_drained() {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, true).await;
    let started = ok(run_decommission(&fx.local, request(options(), Some(REMOTE_DEVICE_ID))).await)
        ["record"]
        .clone();
    assert_eq!(started["state"], "waiting");
    let mut abort = request(options(), None);
    abort.abort = true;
    let aborted = ok(run_decommission(&fx.local, abort).await);
    assert_eq!(aborted["record"]["state"], "aborted", "{aborted}");
    assert_eq!(stage(&aborted["record"], "wait_runs")["reason"], "aborted");
    // The run ends: the watcher does nothing more.
    finish_remote_run(&fx);
    // discipline-allow: test-fixed-sleep gives the (stopped) watcher several poll intervals to prove it stays stopped
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(wait_for_state(&fx, "aborted").await["state"], "aborted");
    assert!(hooks.finalizers.lock().unwrap().is_empty());
    assert_eq!(hooks.leaves.load(Ordering::SeqCst), 0);
    assert!(
        !drain_registry_for_host(&fx._remote)
            .state(REMOTE_DEVICE_ID)
            .is_accepting_placements(),
        "B stays drained"
    );
    assert!(fx.pen_links.is_bound_device(REMOTE_DEVICE_ID));
}

#[tokio::test]
async fn the_machine_refuses_a_teardown_it_was_not_drained_for_or_that_names_another_machine() {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, false).await;
    let req = MachineDecommissionTargetRequest {
        uninstall: true,
        leave_mesh: true,
        ..Default::default()
    };
    assert_eq!(
        err_reason(
            handle_peer_decommission(
                &fx._remote,
                MachineDecommissionStep::Finalize,
                "someone-else",
                req
            )
            .await
        ),
        "confirm_mismatch"
    );
    assert_eq!(
        err_reason(
            handle_peer_decommission(
                &fx._remote,
                MachineDecommissionStep::Finalize,
                REMOTE_DEVICE_ID,
                req
            )
            .await
        ),
        "not_drained"
    );
    let mut goat_data = req;
    goat_data.wipe.goat_data = true;
    goat_data.leave_mesh = false;
    ok(set_machine_drain(&fx._remote, REMOTE_DEVICE_ID, MachineDrainAction::Cordon).await);
    assert_eq!(
        err_reason(
            handle_peer_decommission(
                &fx._remote,
                MachineDecommissionStep::Finalize,
                REMOTE_DEVICE_ID,
                goat_data
            )
            .await
        ),
        "invalid_options"
    );
    let first = ok(handle_peer_decommission(
        &fx._remote,
        MachineDecommissionStep::Finalize,
        REMOTE_DEVICE_ID,
        req,
    )
    .await);
    assert_eq!(first["accepted"], true);
    let second = ok(handle_peer_decommission(
        &fx._remote,
        MachineDecommissionStep::Finalize,
        REMOTE_DEVICE_ID,
        req,
    )
    .await);
    assert_eq!(
        second["alreadyFinalizing"], true,
        "a repeated finalize answers the first receipt"
    );
    // Another teardown (other options or another operation) never passes for this one.
    let mut other = req;
    other.wipe.caches = true;
    other.operation = 7;
    assert_eq!(
        err_reason(
            handle_peer_decommission(
                &fx._remote,
                MachineDecommissionStep::Finalize,
                REMOTE_DEVICE_ID,
                other
            )
            .await
        ),
        "teardown_mismatch"
    );
    wait_for_finalizer(&hooks).await;
    assert_eq!(
        hooks.finalizers.lock().unwrap().len(),
        1,
        "one teardown only"
    );
}

#[tokio::test]
async fn a_machine_that_does_not_leave_is_revoked_and_an_unreachable_one_is_retried() {
    let hooks = FakeHooks::new(true);
    let fx = fixture(&hooks, false).await;
    // Unreachable B: the drain cannot reach it, so nothing past the drain runs.
    fx.remote_online.store(false, Ordering::SeqCst);
    let failed = ok(run_decommission(&fx.local, request(options(), Some(REMOTE_DEVICE_ID))).await)
        ["record"]
        .clone();
    assert_eq!(failed["state"], "failed", "{failed}");
    assert_eq!(
        stage(&failed, "drain")["reason"],
        "drain_not_fleet_wide",
        "{failed}"
    );
    assert!(hooks.finalizers.lock().unwrap().is_empty());
    // Back online: the same call retries the drain and goes on; B stays a member, so hub A revokes it.
    fx.remote_online.store(true, Ordering::SeqCst);
    let done =
        ok(run_decommission(&fx.local, request(options(), Some(REMOTE_DEVICE_ID))).await)["record"]
            .clone();
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(stage(&done, "drain")["attempts"], 2);
    assert_eq!(stage(&done, "pen_leave")["reason"], "revoked");
    assert_eq!(hooks.revokes.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn forget_reaches_another_hub_over_pen2_and_never_forgets_the_machine_itself() {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, false).await;
    let answer = ask_peer_to_forget(&fx.local, REMOTE_DEVICE_ID, "retired-vm-9")
        .await
        .unwrap();
    assert_eq!(answer["deviceId"], "retired-vm-9");
    assert_eq!(answer["forgotten"], false, "B had no binding for it");
    let refused = ask_peer_to_forget(&fx.local, REMOTE_DEVICE_ID, REMOTE_DEVICE_ID)
        .await
        .unwrap_err();
    assert!(refused.starts_with("cannot_forget_self"), "{refused}");
}

#[cfg(unix)]
#[tokio::test]
async fn the_power_off_hook_is_checked_before_anything_runs_and_runs_without_a_shell() {
    use goat2_contracts::MachineDecommissionPowerOff;
    use std::os::unix::fs::PermissionsExt;
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, false).await;
    let mut opts = options();
    opts.power_off = MachineDecommissionPowerOff::ProviderHook;
    // No hook configured: refused up front, nothing changed.
    assert_eq!(
        err_reason(run_decommission(&fx.local, request(opts, Some(REMOTE_DEVICE_ID))).await),
        "poweroff_hook_missing"
    );
    assert_eq!(
        drain_registry_for_host(&fx._remote).state(REMOTE_DEVICE_ID),
        DrainState::Active
    );

    let dir = fx.local.options().data_dir.clone();
    let script = dir.join("stop-vm.sh");
    let out = dir.join("stop-vm.out");
    std::fs::write(
        &script,
        format!("#!/bin/sh\nprintf '%s|' \"$@\" > '{}'\n", out.display()),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        dir.join("decommission-hooks.json"),
        json!({"machines": {REMOTE_DEVICE_ID: {"provider": "custom-cmd", "argv": [script, "--name", "{name}", "{nodeId}"], "timeoutSecs": 20, "graceSecs": 0}}}).to_string(),
    )
    .unwrap();
    let mut preview = request(opts, None);
    preview.dry_run = true;
    let planned = ok(run_decommission(&fx.local, preview).await)["record"].clone();
    assert_eq!(
        stage(&planned, "poweroff_hook")["data"]["argv"][2],
        "Remote Box",
        "{planned}"
    );
    assert!(!out.exists(), "a dry run never runs the hook");

    let done =
        ok(run_decommission(&fx.local, request(opts, Some(REMOTE_DEVICE_ID))).await)["record"]
            .clone();
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(stage(&done, "poweroff_hook")["data"]["exitCode"], 0);
    assert_eq!(
        std::fs::read_to_string(&out).unwrap(),
        format!("--name|Remote Box|{REMOTE_DEVICE_ID}|")
    );
}

#[tokio::test]
async fn a_finalizer_that_cannot_start_fails_the_stage_before_the_machine_leaves_and_a_retry_recovers()
 {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, false).await;
    hooks.fail_start.store(true, Ordering::SeqCst);
    let failed = ok(run_decommission(&fx.local, request(options(), Some(REMOTE_DEVICE_ID))).await)
        ["record"]
        .clone();
    assert_eq!(failed["state"], "failed", "{failed}");
    assert_eq!(
        stage(&failed, "uninstall_wipe")["reason"],
        "finalizer_failed",
        "{failed}"
    );
    assert_eq!(
        hooks.leaves.load(Ordering::SeqCst),
        0,
        "B stays in the mesh so the hub can retry"
    );
    assert!(fx.pen_links.is_bound_device(REMOTE_DEVICE_ID));
    hooks.fail_start.store(false, Ordering::SeqCst);
    let done =
        ok(run_decommission(&fx.local, request(options(), Some(REMOTE_DEVICE_ID))).await)["record"]
            .clone();
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(stage(&done, "uninstall_wipe")["attempts"], 2);
    assert_eq!(hooks.finalizers.lock().unwrap().len(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn a_path_the_machine_cannot_remove_stops_its_teardown_before_it_leaves() {
    use std::os::unix::fs::PermissionsExt;
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, false).await;
    let stuck = fx._remote.options().data_dir.join("worktrees/locked");
    std::fs::create_dir_all(stuck.join("inner")).unwrap();
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o555)).unwrap();
    let failed = ok(run_decommission(&fx.local, request(options(), Some(REMOTE_DEVICE_ID))).await)
        ["record"]
        .clone();
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(failed["state"], "failed", "{failed}");
    assert_eq!(
        stage(&failed, "uninstall_wipe")["reason"],
        "wipe_incomplete",
        "{failed}"
    );
    assert!(
        hooks.finalizers.lock().unwrap().is_empty(),
        "nothing else is stopped"
    );
    assert_eq!(
        hooks.leaves.load(Ordering::SeqCst),
        0,
        "B stays in the mesh"
    );
    // Fixed: the same call starts the teardown over and finishes.
    let done =
        ok(run_decommission(&fx.local, request(options(), Some(REMOTE_DEVICE_ID))).await)["record"]
            .clone();
    assert_eq!(done["state"], "done", "{done}");
    assert!(!fx._remote.options().data_dir.join("worktrees").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_machine_that_had_to_be_revoked_is_not_powered_off_automatically() {
    use goat2_contracts::MachineDecommissionPowerOff;
    use std::os::unix::fs::PermissionsExt;
    let hooks = FakeHooks::new(true);
    let fx = fixture(&hooks, false).await;
    let dir = fx.local.options().data_dir.clone();
    let script = dir.join("stop-vm.sh");
    let out = dir.join("stop-vm.out");
    std::fs::write(&script, format!("#!/bin/sh\ntouch '{}'\n", out.display())).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        dir.join("decommission-hooks.json"),
        json!({"default": {"provider": "custom-cmd", "argv": [script], "graceSecs": 0}})
            .to_string(),
    )
    .unwrap();
    let mut opts = options();
    opts.power_off = MachineDecommissionPowerOff::ProviderHook;
    let rec =
        ok(run_decommission(&fx.local, request(opts, Some(REMOTE_DEVICE_ID))).await)["record"]
            .clone();
    assert_eq!(stage(&rec, "pen_leave")["reason"], "revoked", "{rec}");
    assert_eq!(
        stage(&rec, "poweroff_hook")["reason"],
        "teardown_unconfirmed",
        "{rec}"
    );
    assert!(
        !out.exists(),
        "the VM is not stopped while its teardown is unconfirmed"
    );
}

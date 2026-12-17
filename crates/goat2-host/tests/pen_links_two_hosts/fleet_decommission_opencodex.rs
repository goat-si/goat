//! The decommission's OpenCodex cleanup (detach the machine's Child link, revoke hub A's recorded Home links) over the
//! real two-host pipeline. Hub A's own OpenCodex and, where named, the machine's answers are faked ([OcFake]); every
//! other RPC, record and stage runs for real.

use super::*;

use goat2_contracts::opencodex_child_link::{
    OpenCodexChildLinkRequest, OpenCodexChildLinkState, OpenCodexChildLinkStatus,
};
use goat2_host::control::decommission::SystemDecommissionHooks;
use goat2_host_ports::control::decommission_opencodex::{
    CHILD_BUDGET, ChildLinkAnswer, HOME_BUDGET,
};
use goat2_host_service::service::opencodex_home_links::{
    HomeLinkLedger, HomeLinksRead, IssuedHomeLink,
};

const LINK: &str = "lnk_00000000000000aa";
const NEWER: &str = "lnk_00000000000000bb";
const KEY: &str = "ocx_data_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// What the machine answers `opencodex_child_link`.
#[derive(Clone, Default)]
pub(super) enum ChildMode {
    /// The real Pen 2 call to B (B answers `not_pen_member` in this harness: it has no Pen delivery).
    #[default]
    Real,
    /// These answers to status and detach.
    Answer {
        status: ChildLinkAnswer,
        detach: ChildLinkAnswer,
    },
    /// B goes offline as the cleanup starts, then the real call.
    Vanish,
    /// B never answers.
    Hang,
    /// B answers (unreachable) only once the test releases it.
    Gate,
}

pub(super) struct OcFake {
    events: Mutex<Vec<String>>,
    child: Mutex<ChildMode>,
    home: Mutex<HomeLinksRead>,
    revoke_ok: AtomicBool,
    child_budget: Mutex<Duration>,
    online: Mutex<Option<Arc<AtomicBool>>>,
    release: tokio::sync::Notify,
}

impl Default for OcFake {
    fn default() -> Self {
        Self {
            events: Mutex::new(Vec::new()),
            child: Mutex::new(ChildMode::Real),
            home: Mutex::new(HomeLinksRead::NoOpenCodex),
            revoke_ok: AtomicBool::new(true),
            child_budget: Mutex::new(CHILD_BUDGET),
            online: Mutex::new(None),
            release: tokio::sync::Notify::new(),
        }
    }
}

impl OcFake {
    pub(super) fn event(&self, event: impl Into<String>) {
        self.events.lock().unwrap().push(event.into());
    }

    fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }

    pub(super) async fn child(
        &self,
        host: &Host,
        device_id: &str,
        pen_node_id: &str,
        request: OpenCodexChildLinkRequest,
    ) -> ChildLinkAnswer {
        assert_eq!(device_id, REMOTE_DEVICE_ID);
        let is_status = match &request {
            OpenCodexChildLinkRequest::Status {} => {
                self.event("child status");
                true
            }
            OpenCodexChildLinkRequest::Detach { link_id } => {
                self.event(format!("child detach {link_id}"));
                false
            }
            OpenCodexChildLinkRequest::Attach { .. } => panic!("a decommission never attaches"),
        };
        let mode = self.child.lock().unwrap().clone();
        match mode {
            ChildMode::Real => {
                SystemDecommissionHooks
                    .opencodex_child_link(host, device_id, pen_node_id, request)
                    .await
            }
            ChildMode::Answer { status, detach } => {
                if is_status {
                    status
                } else {
                    detach
                }
            }
            ChildMode::Vanish => {
                if let Some(online) = self.online.lock().unwrap().as_ref() {
                    online.store(false, Ordering::SeqCst);
                }
                SystemDecommissionHooks
                    .opencodex_child_link(host, device_id, pen_node_id, request)
                    .await
            }
            ChildMode::Hang => std::future::pending().await,
            ChildMode::Gate => {
                self.release.notified().await;
                ChildLinkAnswer::Unreachable
            }
        }
    }

    pub(super) async fn home_links(&self) -> HomeLinksRead {
        self.event("home status");
        self.home.lock().unwrap().clone()
    }

    pub(super) fn home_revoke(&self, link_id: &str) -> bool {
        self.event(format!("home revoke {link_id}"));
        self.revoke_ok.load(Ordering::SeqCst)
    }

    pub(super) fn budgets(&self) -> (Duration, Duration) {
        (*self.child_budget.lock().unwrap(), HOME_BUDGET)
    }
}

fn owned(link: &str) -> ChildLinkAnswer {
    let mut s = OpenCodexChildLinkStatus::detached();
    s.state = OpenCodexChildLinkState::Attached;
    s.owned_by_caller = true;
    s.link_id = Some(link.to_owned());
    s.tunnel_port = Some(19_200);
    s.forward_running = true;
    ChildLinkAnswer::Status(s)
}

fn detached() -> ChildLinkAnswer {
    ChildLinkAnswer::Status(OpenCodexChildLinkStatus::detached())
}

fn ledger(fx: &TwoHostFixture) -> HomeLinkLedger {
    HomeLinkLedger::new(&fx.local.options().data_dir)
}

/// Hub A issued `link` (generation `generation`) for B and recorded it.
fn record_issued(fx: &TwoHostFixture, link: &str, generation: u64) {
    ledger(fx)
        .record_issued(IssuedHomeLink {
            device_id: REMOTE_DEVICE_ID.into(),
            pen_node_id: REMOTE_PEN_NODE.into(),
            link_id: link.into(),
            instance_id: REMOTE_DEVICE_ID.into(),
            generation,
            issued_at_ms: 1,
        })
        .unwrap();
}

fn recorded(fx: &TwoHostFixture) -> Vec<String> {
    ledger(fx)
        .for_machine(REMOTE_DEVICE_ID, REMOTE_PEN_NODE)
        .unwrap()
        .into_iter()
        .map(|l| l.link_id)
        .collect()
}

/// Hub A's `ocx link status --json` with these lease rows (link, generation).
fn home_status(rows: &[(&str, u64)]) -> HomeLinksRead {
    let links: Vec<Value> = rows
        .iter()
        .map(|(id, generation)| json!({"id": id, "alias": REMOTE_DEVICE_ID, "lease": {"instanceId": REMOTE_DEVICE_ID, "generation": generation, "expiresAt": "2030-01-01T00:00:00Z"}}))
        .collect();
    HomeLinksRead::Links(json!({"links": links}).to_string())
}

fn set(hooks: &FakeHooks, child: ChildMode, home: HomeLinksRead) {
    *hooks.oc.child.lock().unwrap() = child;
    *hooks.oc.home.lock().unwrap() = home;
}

fn position(events: &[String], event: &str) -> usize {
    events
        .iter()
        .position(|e| e == event)
        .unwrap_or_else(|| panic!("no {event} in {events:?}"))
}

fn opts(uninstall: bool, leave: bool, forget: bool) -> MachineDecommissionOptions {
    MachineDecommissionOptions {
        uninstall,
        leave_mesh: leave,
        forget_across_fleet: forget,
        ..Default::default()
    }
}

#[tokio::test]
async fn an_online_child_is_detached_and_its_recorded_lease_revoked_before_the_machine_tears_down()
{
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, false).await;
    record_issued(&fx, LINK, 1);
    set(
        &hooks,
        ChildMode::Answer {
            status: owned(LINK),
            detach: detached(),
        },
        home_status(&[(LINK, 1)]),
    );
    let done =
        ok(run_decommission(&fx.local, request(options(), Some(REMOTE_DEVICE_ID))).await)["record"]
            .clone();
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(done["opencodexCleanup"], true);
    let events = hooks.oc.events();
    let detach = position(&events, &format!("child detach {LINK}"));
    let revoke = position(&events, &format!("home revoke {LINK}"));
    assert!(
        position(&events, "child status") < detach && detach < revoke,
        "{events:?}"
    );
    assert!(revoke < position(&events, "finalizer"), "{events:?}");
    assert!(revoke < position(&events, "leave"), "{events:?}");
    let wipe = stage(&done, "uninstall_wipe");
    let oc = &wipe["data"]["opencodex"];
    assert_eq!(oc["child"]["outcome"], "detached", "{done}");
    assert_eq!(oc["child"]["linkId"], LINK);
    assert_eq!(oc["home"]["outcome"], "done");
    assert_eq!(oc["home"]["revoked"], json!([LINK]));
    // The machine's own receipt is kept beside it.
    assert_eq!(wipe["data"]["phase"], "handed_off", "{done}");
    assert!(recorded(&fx).is_empty(), "a revoked link is forgotten");
    // Only the first retiring stage runs it.
    assert!(stage(&done, "pen_leave")["data"].get("opencodex").is_none());
    assert_eq!(events.iter().filter(|e| *e == "child status").count(), 1);
}

#[tokio::test]
async fn a_machine_that_vanishes_does_not_block_and_its_recorded_lease_is_still_revoked() {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, false).await;
    *hooks.oc.online.lock().unwrap() = Some(fx.remote_online.clone());
    record_issued(&fx, LINK, 1);
    set(&hooks, ChildMode::Vanish, home_status(&[(LINK, 1)]));
    // Leave the mesh and forget, no uninstall: the machine is gone, so the hub revokes it from Pen.
    let done = ok(run_decommission(
        &fx.local,
        request(opts(false, true, true), Some(REMOTE_DEVICE_ID)),
    )
    .await)["record"]
        .clone();
    assert_eq!(done["state"], "done", "{done}");
    let oc = &stage(&done, "pen_leave")["data"]["opencodex"];
    assert_eq!(oc["child"]["outcome"], "unreachable", "{done}");
    assert_eq!(oc["home"]["revoked"], json!([LINK]));
    assert_eq!(stage(&done, "pen_leave")["reason"], "revoked");
    assert_eq!(stage(&done, "fleet_forget")["status"], "done");
    let events = hooks.oc.events();
    assert!(
        !events.iter().any(|e| e.starts_with("child detach")),
        "{events:?}"
    );
    assert!(position(&events, &format!("home revoke {LINK}")) < position(&events, "pen revoke"));
}

#[tokio::test]
async fn a_child_that_never_answers_times_out_and_the_teardown_goes_on() {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, false).await;
    *hooks.oc.child_budget.lock().unwrap() = Duration::from_millis(300);
    record_issued(&fx, LINK, 1);
    set(&hooks, ChildMode::Hang, home_status(&[(LINK, 1)]));
    let done =
        ok(run_decommission(&fx.local, request(options(), Some(REMOTE_DEVICE_ID))).await)["record"]
            .clone();
    assert_eq!(done["state"], "done", "{done}");
    let oc = &stage(&done, "uninstall_wipe")["data"]["opencodex"];
    assert_eq!(oc["child"]["outcome"], "timed_out", "{done}");
    assert_eq!(oc["home"]["revoked"], json!([LINK]));
    assert_eq!(hooks.finalizers.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_machine_without_a_link_is_asked_over_pen2_and_nothing_else_changes() {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, false).await;
    // The real call: B answers (in this harness it refuses: no Pen delivery), hub A has no recorded link.
    let done =
        ok(run_decommission(&fx.local, request(options(), Some(REMOTE_DEVICE_ID))).await)["record"]
            .clone();
    assert_eq!(done["state"], "done", "{done}");
    let oc = &stage(&done, "uninstall_wipe")["data"]["opencodex"];
    assert_eq!(oc["child"]["outcome"], "refused", "{done}");
    assert_eq!(oc["child"]["reason"], "not_pen_member");
    assert_eq!(oc["home"]["outcome"], "none");
    assert_eq!(oc["frozen"]["homeLinks"], json!([]));
    let events = hooks.oc.events();
    assert_eq!(
        events.iter().filter(|e| e.starts_with("child")).count(),
        1,
        "{events:?}"
    );
    assert!(
        !events.iter().any(|e| e.starts_with("home")),
        "nothing asks hub A's OpenCodex: {events:?}"
    );
    assert_eq!(hooks.finalizers.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_hub_without_opencodex_keeps_its_record_and_finishes() {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, false).await;
    record_issued(&fx, LINK, 1);
    set(
        &hooks,
        ChildMode::Answer {
            status: detached(),
            detach: detached(),
        },
        HomeLinksRead::NoOpenCodex,
    );
    let done =
        ok(run_decommission(&fx.local, request(options(), Some(REMOTE_DEVICE_ID))).await)["record"]
            .clone();
    assert_eq!(done["state"], "done", "{done}");
    let oc = &stage(&done, "uninstall_wipe")["data"]["opencodex"];
    assert_eq!(oc["child"]["outcome"], "not_attached");
    assert_eq!(oc["home"]["outcome"], "no_opencodex");
    assert_eq!(recorded(&fx), [LINK], "kept for a retry");
}

#[tokio::test]
async fn no_key_or_peer_text_reaches_the_answer_or_the_records() {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, false).await;
    record_issued(&fx, LINK, 1);
    let mut status = OpenCodexChildLinkStatus::detached();
    status.state = OpenCodexChildLinkState::Failed;
    status.owned_by_caller = true;
    status.link_id = Some(LINK.into());
    status.last_error = Some(format!("forward printed {KEY} and Bearer sk-secret"));
    set(
        &hooks,
        ChildMode::Answer {
            status: ChildLinkAnswer::Status(status),
            detach: ChildLinkAnswer::Refused("detach_failed"),
        },
        HomeLinksRead::Links(
            json!({"links": [{"id": LINK, "alias": KEY, "lease": {"instanceId": REMOTE_DEVICE_ID, "generation": 1, "expiresAt": "2030-01-01T00:00:00Z"}}]})
                .to_string(),
        ),
    );
    hooks.oc.revoke_ok.store(false, Ordering::SeqCst);
    let answer = ok(run_decommission(&fx.local, request(options(), Some(REMOTE_DEVICE_ID))).await);
    let oc = &stage(&answer["record"], "uninstall_wipe")["data"]["opencodex"];
    assert_eq!(oc["child"]["outcome"], "failed", "{answer}");
    assert_eq!(oc["child"]["reason"], "detach_failed");
    assert_eq!(oc["home"]["failed"], json!([LINK]));
    let records = std::fs::read_to_string(
        fx.local
            .options()
            .data_dir
            .join(goat2_host::control::decommission::RECORDS_FILE),
    )
    .unwrap();
    for text in [answer.to_string(), records] {
        assert!(!text.contains(KEY) && !text.contains("sk-secret"), "{text}");
    }
    assert_eq!(recorded(&fx), [LINK], "a failed revoke keeps the record");
}

#[tokio::test]
async fn a_forget_only_plan_cleans_up_before_the_forget_and_keeps_its_receipt() {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, false).await;
    set(
        &hooks,
        ChildMode::Answer {
            status: owned(LINK),
            detach: detached(),
        },
        HomeLinksRead::NoOpenCodex,
    );
    let done = ok(run_decommission(
        &fx.local,
        request(opts(false, false, true), Some(REMOTE_DEVICE_ID)),
    )
    .await)["record"]
        .clone();
    assert_eq!(done["state"], "done", "{done}");
    let forget = stage(&done, "fleet_forget");
    assert_eq!(
        forget["data"]["opencodex"]["child"]["outcome"], "detached",
        "{done}"
    );
    assert_eq!(
        forget["data"]["local"], true,
        "the forget's own receipt stays: {done}"
    );
    assert!(forget["data"].get("controlRecord").is_some(), "{done}");
    assert!(!fx.pen_links.is_bound_device(REMOTE_DEVICE_ID));
    let events = hooks.oc.events();
    assert!(
        !events.iter().any(|e| e == "finalizer" || e == "leave"),
        "{events:?}"
    );
}

#[tokio::test]
async fn a_retry_acts_only_on_what_its_first_attempt_froze() {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, false).await;
    record_issued(&fx, LINK, 1);
    set(
        &hooks,
        ChildMode::Answer {
            status: owned(LINK),
            detach: detached(),
        },
        home_status(&[(LINK, 1)]),
    );
    hooks.fail_start.store(true, Ordering::SeqCst);
    let failed = ok(run_decommission(&fx.local, request(options(), Some(REMOTE_DEVICE_ID))).await)
        ["record"]
        .clone();
    assert_eq!(
        stage(&failed, "uninstall_wipe")["reason"],
        "finalizer_failed",
        "{failed}"
    );
    assert_eq!(
        stage(&failed, "uninstall_wipe")["data"]["opencodex"]["frozen"]["childLinkId"],
        LINK,
        "{failed}"
    );
    // Meanwhile hub A issued and attached a newer generation for the same machine.
    record_issued(&fx, NEWER, 2);
    set(
        &hooks,
        ChildMode::Answer {
            status: owned(NEWER),
            detach: detached(),
        },
        home_status(&[(NEWER, 2)]),
    );
    hooks.fail_start.store(false, Ordering::SeqCst);
    let done =
        ok(run_decommission(&fx.local, request(options(), Some(REMOTE_DEVICE_ID))).await)["record"]
            .clone();
    assert_eq!(done["state"], "done", "{done}");
    let oc = &stage(&done, "uninstall_wipe")["data"]["opencodex"];
    assert_eq!(oc["child"]["outcome"], "replaced", "{done}");
    assert_eq!(oc["home"]["gone"], json!([LINK]));
    assert_eq!(oc["home"]["revoked"], json!([]));
    let events = hooks.oc.events();
    assert!(
        !events.contains(&format!("child detach {NEWER}")),
        "{events:?}"
    );
    assert!(
        !events.contains(&format!("home revoke {NEWER}")),
        "{events:?}"
    );
    assert_eq!(
        recorded(&fx),
        [NEWER],
        "the newer link is not this decommission's"
    );
}

#[tokio::test]
async fn a_record_from_before_the_cleanup_and_a_drain_only_plan_never_run_it() {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, true).await;
    set(
        &hooks,
        ChildMode::Answer {
            status: owned(LINK),
            detach: detached(),
        },
        HomeLinksRead::NoOpenCodex,
    );
    let mut busy = options();
    busy.mode = MachineDecommissionMode::FailIfBusy;
    let failed =
        ok(run_decommission(&fx.local, request(busy, Some(REMOTE_DEVICE_ID))).await)["record"]
            .clone();
    assert_eq!(failed["state"], "failed", "{failed}");
    // As a record written before this step existed: no flag.
    store_for_host(&fx.local)
        .update(REMOTE_DEVICE_ID, |r| {
            let mut next = r?.clone();
            next.opencodex_cleanup = None;
            Some((next, ()))
        })
        .unwrap();
    finish_remote_run(&fx);
    let done =
        ok(run_decommission(&fx.local, request(busy, Some(REMOTE_DEVICE_ID))).await)["record"]
            .clone();
    assert_eq!(done["state"], "done", "{done}");
    assert!(done.get("opencodexCleanup").is_none(), "{done}");
    assert!(
        hooks.oc.events().iter().all(|e| !e.starts_with("child")),
        "{:?}",
        hooks.oc.events()
    );

    // A plan that only drains keeps the machine in the fleet and its link.
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, false).await;
    set(
        &hooks,
        ChildMode::Answer {
            status: owned(LINK),
            detach: detached(),
        },
        HomeLinksRead::NoOpenCodex,
    );
    let done = ok(run_decommission(
        &fx.local,
        request(opts(false, false, false), Some(REMOTE_DEVICE_ID)),
    )
    .await)["record"]
        .clone();
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(done["opencodexCleanup"], false);
    assert!(hooks.oc.events().is_empty(), "{:?}", hooks.oc.events());
}

#[tokio::test]
async fn the_dry_run_discloses_the_cleanup_and_asks_nothing() {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, false).await;
    record_issued(&fx, LINK, 1);
    let mut req = request(options(), None);
    req.dry_run = true;
    let preview = ok(run_decommission(&fx.local, req).await)["record"].clone();
    assert_eq!(preview["opencodexCleanup"], true, "{preview}");
    let planned = &stage(&preview, "uninstall_wipe")["data"]["opencodex"]["planned"];
    assert_eq!(planned["detachChildLink"], true, "{preview}");
    assert_eq!(planned["recordedHomeLinks"], 1);
    assert!(hooks.oc.events().is_empty());
    assert_eq!(recorded(&fx), [LINK]);
}

#[tokio::test]
async fn an_abort_while_the_cleanup_runs_keeps_its_outcome_and_runs_nothing_after_the_stage() {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, false).await;
    set(&hooks, ChildMode::Gate, HomeLinksRead::NoOpenCodex);
    let local = fx.local.clone();
    let run = tokio::spawn(async move {
        run_decommission(&local, request(options(), Some(REMOTE_DEVICE_ID))).await
    });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !hooks.oc.events().contains(&"child status".to_owned()) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the cleanup never started"
        );
        // discipline-allow: test-fixed-sleep bounded poll (10 s) until the cleanup asked the machine
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut abort = request(options(), None);
    abort.abort = true;
    let aborted = ok(run_decommission(&fx.local, abort).await);
    assert_eq!(aborted["startedStage"], "uninstall_wipe", "{aborted}");
    // The Child answers only now, after the abort was recorded.
    hooks.oc.release.notify_one();
    let _ = run.await.unwrap();
    let record = wait_for_state(&fx, "aborted").await;
    assert_eq!(
        stage(&record, "uninstall_wipe")["data"]["opencodex"]["child"]["outcome"],
        "unreachable",
        "{record}"
    );
    assert_eq!(stage(&record, "pen_leave")["status"], "pending", "{record}");
    assert_eq!(
        stage(&record, "fleet_forget")["status"],
        "pending",
        "{record}"
    );
}

#[tokio::test]
async fn a_device_answering_on_another_pen_node_is_never_asked() {
    let hooks = FakeHooks::new(false);
    let fx = fixture(&hooks, true).await;
    record_issued(&fx, LINK, 1);
    let mut busy = opts(false, false, true);
    busy.mode = MachineDecommissionMode::FailIfBusy;
    let failed =
        ok(run_decommission(&fx.local, request(busy, Some(REMOTE_DEVICE_ID))).await)["record"]
            .clone();
    assert_eq!(failed["state"], "failed", "{failed}");
    // The decommission pinned another Pen node than the one now answering for the device.
    store_for_host(&fx.local)
        .update(REMOTE_DEVICE_ID, |r| {
            let mut next = r?.clone();
            next.pen_node_id = Some("cccccccccccccccccccccccccc".into());
            Some((next, ()))
        })
        .unwrap();
    finish_remote_run(&fx);
    let done =
        ok(run_decommission(&fx.local, request(busy, Some(REMOTE_DEVICE_ID))).await)["record"]
            .clone();
    assert_eq!(done["state"], "done", "{done}");
    let oc = &stage(&done, "fleet_forget")["data"]["opencodex"];
    assert_eq!(oc["child"]["outcome"], "identity_changed", "{done}");
    // Its recorded link names B's real Pen node, not the pinned one: nothing is revoked.
    assert_eq!(oc["home"]["outcome"], "none", "{done}");
    assert_eq!(recorded(&fx), [LINK]);
}

/// A restart (or a lost save) after the cleanup's stage started, before its targets were kept: the resumed stage asks
/// and changes nothing, even though a replacement link is attached and recorded by then.
#[tokio::test]
async fn a_stage_resumed_after_a_restart_mid_cleanup_never_looks_targets_up_again() {
    for marker in [
        None,
        Some(goat2_host_ports::control::decommission_opencodex::attempt_started()),
    ] {
        let hooks = FakeHooks::new(false);
        let fx = fixture(&hooks, true).await;
        let mut busy = options();
        busy.mode = MachineDecommissionMode::FailIfBusy;
        let failed =
            ok(run_decommission(&fx.local, request(busy, Some(REMOTE_DEVICE_ID))).await)["record"]
                .clone();
        assert_eq!(failed["state"], "failed", "{failed}");
        // As the record stood when the host stopped: the stage started once, nothing kept.
        store_for_host(&fx.local)
            .update(REMOTE_DEVICE_ID, |r| {
                let mut next = r?.clone();
                let receipt = next.stages.iter_mut().find(|s| {
                    s.stage == goat2_contracts::MachineDecommissionStage::UninstallWipe
                })?;
                receipt.status = goat2_contracts::MachineDecommissionStageStatus::Running;
                receipt.attempts = 1;
                receipt.data = marker.clone().map(|m| json!({"opencodex": m}));
                Some((next, ()))
            })
            .unwrap();
        record_issued(&fx, NEWER, 2);
        set(
            &hooks,
            ChildMode::Answer {
                status: owned(NEWER),
                detach: detached(),
            },
            home_status(&[(NEWER, 2)]),
        );
        finish_remote_run(&fx);
        let done =
            ok(run_decommission(&fx.local, request(busy, Some(REMOTE_DEVICE_ID))).await)["record"]
                .clone();
        assert_eq!(done["state"], "done", "{done}");
        let oc = &stage(&done, "uninstall_wipe")["data"]["opencodex"];
        assert_eq!(oc["child"]["outcome"], "not_run", "{done}");
        assert_eq!(oc["child"]["reason"], "frozen_unreadable");
        assert!(
            hooks
                .oc
                .events()
                .iter()
                .all(|e| !e.starts_with("child") && !e.starts_with("home")),
            "{:?}",
            hooks.oc.events()
        );
        assert_eq!(recorded(&fx), [NEWER]);
    }
}

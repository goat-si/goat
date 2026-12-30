//! Tests of the observe engine (cua::desktop::observe) against a scripted driver: the v1 read
//! paths DesktopObserveLatency.ts takes, end to end through rendering.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};

use async_trait::async_trait;
use serde_json::{Map, Value, json};

use super::bound::BoundWindow;
use super::observations::ScreenObservations;
use super::observe::{ObserveCall, ObserveDeps, ObserveDriver, run_observe};
use crate::cua::driver::{EnvelopeReply, SizedImage};
use crate::cua::screen_error::ScreenRunError;

struct Fake {
    replies: Mutex<VecDeque<Value>>,
    windows: Mutex<Option<Value>>,
    windows_seq: Mutex<VecDeque<Value>>,
    sent: Mutex<Vec<Value>>,
    list_deadlines: Mutex<Vec<i64>>,
    read_error: bool,
    image: Option<SizedImage>,
    now: AtomicI64,
    /// The helper answers revisions.
    watches: bool,
}

impl Default for Fake {
    fn default() -> Self {
        Self {
            replies: Mutex::default(),
            windows: Mutex::default(),
            windows_seq: Mutex::default(),
            sent: Mutex::default(),
            list_deadlines: Mutex::default(),
            read_error: false,
            image: None,
            now: AtomicI64::new(1_000),
            watches: false,
        }
    }
}

impl Fake {
    fn new(replies: Vec<Value>) -> Self {
        Self {
            replies: Mutex::new(replies.into()),
            ..Self::default()
        }
    }
    fn with_windows(self, windows: Value) -> Self {
        *self.windows.lock().unwrap() = Some(windows);
        self
    }
    fn sent(&self) -> Vec<Value> {
        self.sent.lock().unwrap().clone()
    }
}

fn settled(structured: Value) -> Value {
    json!({"status": "settled", "result": {"content": [], "structuredContent": structured, "isError": false}})
}

#[async_trait]
impl ObserveDriver for Fake {
    async fn read(
        &self,
        _bound: &mut BoundWindow,
        args: Value,
        _deadline_ms: i64,
    ) -> Result<EnvelopeReply, Box<ScreenRunError>> {
        self.sent.lock().unwrap().push(args);
        let next = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("a scripted reply");
        let mut envelope = settled(next);
        envelope["result"]["isError"] = json!(self.read_error);
        Ok(EnvelopeReply {
            envelope,
            images: self.image.iter().cloned().collect(),
        })
    }
    async fn list_windows(
        &self,
        _pid: u64,
        deadline_ms: i64,
    ) -> Result<EnvelopeReply, Box<ScreenRunError>> {
        self.list_deadlines.lock().unwrap().push(deadline_ms);
        let windows = if let Some(next) = self.windows_seq.lock().unwrap().pop_front() {
            next
        } else {
            self.windows
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| json!({"windows": []}))
        };
        Ok(EnvelopeReply {
            envelope: settled(windows),
            images: Vec::new(),
        })
    }
    fn now_ms(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }
    async fn sleep_ms(&self, ms: i64) {
        self.now.fetch_add(ms.max(0), Ordering::SeqCst);
    }
    async fn reports_ax_revision(&self) -> bool {
        self.watches
    }
}

const TREE: &str = "- [0] AXWindow \"Untitled\"\n  - [1] AXScrollArea\n    - [2] AXTextArea = \"hello\"\n  - [3] AXButton \"Bold\"";

fn state(window_id: u64, extra: Value) -> Value {
    let mut base = json!({
        "pid": 42, "window_id": window_id, "window_title": "Untitled",
        "tree_markdown": TREE, "elements_complete": true, "snapshot_id": "snap-1",
        "elements": [
            {"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Untitled", "frame": {"x": 100, "y": 50, "w": 400, "h": 300}},
            {"element_index": 1, "element_token": "t1", "role": "AXScrollArea", "parent_index": 0, "frame": {"x": 100, "y": 80, "w": 400, "h": 270}},
            {"element_index": 2, "element_token": "t2", "role": "AXTextArea", "value": "hello", "parent_index": 1, "editable": true, "frame": {"x": 110, "y": 90, "w": 380, "h": 250}},
            {"element_index": 3, "element_token": "t3", "role": "AXButton", "label": "Bold", "parent_index": 0, "actions": ["AXPress"], "frame": {"x": 120, "y": 55, "w": 30, "h": 20}}
        ]
    });
    if let (Some(map), Value::Object(extra)) = (base.as_object_mut(), extra) {
        map.extend(extra);
    }
    base
}

fn call(capture: bool) -> ObserveCall {
    ObserveCall {
        capture,
        call_id: 3,
        cell_id: "cell".into(),
        deadline_ms: 60_000,
        tree_bytes: 128 * 1024,
        return_bytes: 64 * 1024,
        jpeg: true,
        model_fit: true,
        notifications_ok: true,
        person_inputs: 0,
    }
}

fn target() -> Value {
    json!({"kind": "app", "environmentId": "thread", "runId": "run", "turnId": "turn", "id": "target_1", "generation": 1})
}

fn args(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

#[test]
fn row_numbers_require_unique_matching_entries_and_lines() {
    use super::observe_read::shown_tree;
    let row = json!({"element_index": 1, "element_token": "t1", "role": "AXRow", "label": ""})
        .as_object()
        .unwrap()
        .clone();
    let row_text = "- [1] AXRow\n  - AXStaticText \"Example\"";
    assert!(shown_tree(row_text, Some(std::slice::from_ref(&row))).contains("[1] AXRow"));
    assert!(!shown_tree(row_text, Some(&[row.clone(), row.clone()])).contains("[1]"));
    assert!(
        !shown_tree("- [1] AXRow\n- [1] AXRow", Some(std::slice::from_ref(&row))).contains("[1]")
    );
    assert!(!shown_tree("- [1] AXButton", Some(std::slice::from_ref(&row))).contains("[1]"));
    let spoof = json!({"element_index": 2, "role": "AXStaticText", "label": "x\n- [1] AXRow"})
        .as_object()
        .unwrap()
        .clone();
    assert!(
        !shown_tree("- [2] AXStaticText \"x\n- [1] AXRow\"", Some(&[row, spoof])).contains("[1]")
    );
}

#[test]
fn structural_refusal_messages_are_static_and_explain_each_reason() {
    use super::observe_depth::public_structure_reason;
    for (reason, expected) in [
        ("the read has no tree text", "no tree text"),
        ("some text in this window spans lines", "spans lines"),
        (
            "this read repeats element numbers",
            "repeats element numbers",
        ),
        ("it came back as a diff", "diff"),
    ] {
        let mut error = crate::cua::screen_error::fail("unsupported", "private test content");
        error.public_message = Some(public_structure_reason(reason));
        let mapped = crate::cua::engine::app_error(&error);
        assert!(mapped.message().contains(expected));
        assert!(!mapped.message().contains("private"));
        assert!(mapped.next_step().unwrap().contains("observe({query"));
    }
}

#[tokio::test]
async fn depth_refusal_reaches_app_error_with_specific_reason() {
    let fake = Fake::new(vec![state(
        7,
        json!({"tree_markdown": "- [0] AXWindow \"Untitled\"\n  - [1] AXRow\n  - [1] AXRow"}),
    )]);
    let mut observations = ScreenObservations::default();
    let mut bound = BoundWindow::new(target(), 42, 7, "Synthetic".into());
    let error = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut 1,
        false,
        json!({"depth": 2}),
    )
    .await
    .unwrap_err();
    let mapped = crate::cua::engine::app_error(&error.error);
    assert!(mapped.message().contains("numbers"), "{mapped:?}");
    assert!(
        mapped.next_step().unwrap().contains("observe({query"),
        "{mapped:?}"
    );
}

async fn observe(
    fake: &Fake,
    observations: &mut ScreenObservations,
    bound: &mut BoundWindow,
    epoch: &mut u64,
    capture: bool,
    a: Value,
) -> Result<super::observe::ObserveOutcome, super::observe::ObserveError> {
    let mut deps = ObserveDeps {
        observations,
        known_windows: None,
        epoch,
        secure_fields: &mut Default::default(),
    };
    run_observe(fake, &mut deps, bound, &call(capture), &args(a)).await
}

/// The bound window (7), an untitled app-modal alert in front of it at layer 8, and a window that
/// opened after the cell's last listing, as the pinned macOS driver lists them for a pid.
fn front_modal_listing() -> Value {
    json!({"windows": [
        {"window_id": 7, "pid": 42, "title": "Untitled", "layer": 0, "z_index": 1, "is_on_screen": true,
         "bounds": {"x": 100, "y": 50, "width": 400, "height": 300}},
        {"window_id": 56, "pid": 42, "title": "Share ETA", "layer": 0, "z_index": 0, "is_on_screen": true,
         "bounds": {"x": 600, "y": 50, "width": 300, "height": 300}},
        {"window_id": 55, "pid": 42, "title": "", "layer": 8, "z_index": 2, "is_on_screen": true,
         "bounds": {"x": 150, "y": 100, "width": 300, "height": 150}}
    ]})
}

// A launch-bound handle has no listing in the cell; the read lists the app's windows itself.
#[tokio::test]
async fn other_windows_list_a_front_modal_without_a_cell_listing() {
    let fake = Fake::new(vec![state(7, json!({}))]).with_windows(front_modal_listing());
    let mut observations = ScreenObservations::default();
    let mut bound = BoundWindow::new(target(), 42, 7, "Maps".into());
    let out = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut 1,
        false,
        json!({}),
    )
    .await
    .unwrap();
    assert_eq!(
        out.value["otherWindows"],
        json!([{"window_id": 55, "title": ""}, {"window_id": 56, "title": "Share ETA"}]),
        "{}",
        out.value
    );
}

// The optional window listing after a read leaves the cell's reserve alone: a slow list_windows
// can never use up the time the rest of the cell needs.
#[tokio::test]
async fn other_windows_listing_keeps_the_cell_reserve() {
    let fake = Fake::new(vec![state(7, json!({}))]).with_windows(front_modal_listing());
    let mut observations = ScreenObservations::default();
    let mut bound = BoundWindow::new(target(), 42, 7, "Maps".into());
    observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut 1,
        false,
        json!({}),
    )
    .await
    .unwrap();
    let deadlines = fake.list_deadlines.lock().unwrap().clone();
    assert!(!deadlines.is_empty(), "the read lists the app's windows");
    let limit = call(false).deadline_ms - super::observe::CELL_RESERVE_MS;
    assert!(
        deadlines.iter().all(|d| *d <= limit),
        "list_windows deadlines {deadlines:?} must keep the cell reserve (<= {limit})"
    );
}

fn cua_n1_ghost_state() -> Value {
    json!({
        "pid": 42, "window_id": 7, "degraded": true, "tree_markdown": "", "elements": [],
        "degraded_reason": "ax_window_unresolved: window id 7 not matched in AXWindows",
        "snapshot_id": "snap-ghost"
    })
}

fn cua_n1_bound(explicit_window_id: bool) -> BoundWindow {
    let mut b = BoundWindow::new(target(), 42, 7, "com.apple.TextEdit".into());
    b.bundle_id = Some("com.apple.TextEdit".into());
    b.explicit_window_id = explicit_window_id;
    b
}

#[tokio::test]
async fn cua_n1_implicit_ghost_window_rebinds_safely_on_single_live_replacement() {
    let fake = Fake::new(vec![
        state(7, json!({"window_title": "Open", "snapshot_id": "snap-open"})),
        cua_n1_ghost_state(),
        state(99, json!({"window_title": "Untitled", "snapshot_id": "snap-new"})),
    ])
    .with_windows(json!({
        "windows": [
            {"window_id": 7, "pid": 42, "title": "Open", "is_on_screen": false, "layer": 0, "bounds": {"x": 0, "y": 0, "width": 500, "height": 400}},
            {"window_id": 99, "pid": 42, "title": "Untitled", "is_on_screen": true, "layer": 0, "bounds": {"x": 100, "y": 50, "width": 600, "height": 400}}
        ]
    }));
    let (mut obs, mut bound, mut epoch) = (ScreenObservations::default(), cua_n1_bound(false), 1);
    let first = observe(&fake, &mut obs, &mut bound, &mut epoch, false, json!({}))
        .await
        .expect("initial read");
    let old_obs_id = first.value["observationId"].as_str().unwrap().to_owned();
    let old_ref = first.value["elements"][2]["ref"].clone();

    // Open panel is hidden (`orderOut:`) and replaced by Untitled (99); read-only observe rebinds cleanly.
    let rebound = observe(
        &fake,
        &mut obs,
        &mut bound,
        &mut epoch,
        false,
        json!({"diff": false}),
    )
    .await
    .expect("implicit single replacement must rebind cleanly");

    assert_eq!((bound.window_id, bound.epoch, epoch), (99, 2, 2));
    assert_eq!(rebound.value["targetRef"]["generation"], json!(2));
    assert_eq!(
        rebound.value["windowReplaced"],
        json!({"fromWindowId": 7, "toWindowId": 99, "title": "Untitled"})
    );
    assert!(
        rebound.value["warnings"].as_array().is_some_and(|w| w
            .iter()
            .any(|item| item.as_str().is_some_and(|s| s.contains("99")))),
        "expected windowReplaced warning: {}",
        rebound.value
    );
    assert!(!rebound.value["elements"].as_array().unwrap().is_empty());
    let old_token = obs.index.resolve_element(&super::observations::ElementRef {
        id: old_ref["id"].as_str().unwrap().into(),
        target_id: "target_1".into(),
        observation_id: old_obs_id,
        surface_generation: 1,
    });
    assert_eq!(
        old_token, None,
        "old element tokens must be retired on rebind"
    );
}

#[tokio::test]
async fn cua_n1_explicit_window_id_and_ambiguous_replacements_fail_closed_with_candidates() {
    // 1. Explicit windowId bind must NEVER auto-rebind even with a single live replacement.
    let fake_explicit = Fake::new(vec![cua_n1_ghost_state()]).with_windows(json!({
        "windows": [
            {"window_id": 7, "pid": 42, "title": "Open", "is_on_screen": false, "layer": 0, "bounds": {"x": 0, "y": 0, "width": 500, "height": 400}},
            {"window_id": 99, "pid": 42, "title": "Untitled", "is_on_screen": true, "layer": 0, "bounds": {"x": 100, "y": 50, "width": 600, "height": 400}}
        ]
    }));
    let (mut obs, mut bound_explicit) = (ScreenObservations::default(), cua_n1_bound(true));
    let err = observe(
        &fake_explicit,
        &mut obs,
        &mut bound_explicit,
        &mut 1,
        false,
        json!({"diff": false}),
    )
    .await
    .expect_err("explicit window_id must fail closed with window_gone");
    assert_eq!(err.error.detail.as_deref(), Some("window_gone"));
    assert!(err.error.next_step.contains("window_id: 7"));
    assert!(err.evict_target && bound_explicit.window_id == 7);
    assert_eq!(err.error.candidate_windows.len(), 1);
    assert_eq!(err.error.candidate_windows[0].window_id, 99);
    assert_eq!(err.error.candidate_windows[0].title, "Untitled");

    // 2. Implicit bind with multiple ambiguous replacement windows must fail closed with all candidates.
    let fake_ambiguous = Fake::new(vec![cua_n1_ghost_state()]).with_windows(json!({
        "windows": [
            {"window_id": 7, "pid": 42, "title": "Open", "is_on_screen": false, "layer": 0, "bounds": {"x": 0, "y": 0, "width": 500, "height": 400}},
            {"window_id": 99, "pid": 42, "title": "Untitled", "is_on_screen": true, "layer": 0, "bounds": {"x": 100, "y": 50, "width": 600, "height": 400}},
            {"window_id": 100, "pid": 42, "title": "Notes.rtf", "is_on_screen": true, "layer": 0, "bounds": {"x": 140, "y": 90, "width": 600, "height": 400}}
        ]
    }));
    let mut bound_ambiguous = cua_n1_bound(false);
    let err2 = observe(
        &fake_ambiguous,
        &mut obs,
        &mut bound_ambiguous,
        &mut 1,
        false,
        json!({"diff": false}),
    )
    .await
    .expect_err("ambiguous replacement must fail closed");
    assert_eq!(err2.error.detail.as_deref(), Some("window_gone"));
    assert_eq!(err2.error.candidate_windows.len(), 2);
}

#[tokio::test]
async fn cua_n1_transient_ax_unresolved_on_still_live_window_never_rebinds_or_evicts() {
    let still_live = json!({
        "windows": [
            {"window_id": 7, "pid": 42, "title": "Doc A", "is_on_screen": true, "layer": 0, "bounds": {"x": 0, "y": 0, "width": 500, "height": 400}},
            {"window_id": 99, "pid": 42, "title": "Doc B", "is_on_screen": true, "layer": 0, "bounds": {"x": 100, "y": 50, "width": 600, "height": 400}}
        ]
    });
    // Previously observed implicit window 7 hits transient ax_window_unresolved while remaining
    // is_on_screen: true throughout the fade poll window -> must stay on window 7, NEVER rebind to 99.
    let fake_implicit = Fake::new(vec![cua_n1_ghost_state()]).with_windows(still_live.clone());
    let (mut obs, mut bound_implicit) = (ScreenObservations::default(), cua_n1_bound(false));
    bound_implicit.full_observation_id = Some("obs_prev".into());
    let out = observe(
        &fake_implicit,
        &mut obs,
        &mut bound_implicit,
        &mut 1,
        false,
        json!({"diff": false}),
    )
    .await
    .expect("still-live window must not be evicted or rebound");
    assert_eq!(bound_implicit.window_id, 7);
    assert!(out.value.get("windowReplaced").is_none());

    // Same for explicit windowId: stays bound and is NOT evicted as window_gone.
    let fake_explicit = Fake::new(vec![cua_n1_ghost_state()]).with_windows(still_live);
    let mut bound_explicit = cua_n1_bound(true);
    bound_explicit.full_observation_id = Some("obs_prev".into());
    observe(
        &fake_explicit,
        &mut obs,
        &mut bound_explicit,
        &mut 1,
        false,
        json!({"diff": false}),
    )
    .await
    .expect("still-live explicit window must not be falsely evicted");
    assert_eq!(bound_explicit.window_id, 7);
}

/// A helper that watches accessibility notifications, in front of the scripted driver.
fn watched(replies: Vec<Value>) -> Fake {
    Fake {
        watches: true,
        ..Fake::new(replies)
    }
}

fn unreported(revision: &str) -> Value {
    json!({"pid": 42, "window_id": 7, "snapshot_id": "snap-1", "since_status": "no_change", "ax_revision": revision,
        "ax_unchanged": {"basis": "notifications", "tree_age_ms": 40}})
}

struct Delta {
    observations: ScreenObservations,
    bound: BoundWindow,
    epoch: u64,
    base: String,
}

impl Delta {
    fn new() -> Self {
        Self {
            observations: ScreenObservations::default(),
            bound: BoundWindow::new(target(), 42, 7, "TextEdit".into()),
            epoch: 1,
            base: String::new(),
        }
    }
    async fn read(&mut self, fake: &Fake, args: Value) -> Value {
        let value = observe(
            fake,
            &mut self.observations,
            &mut self.bound,
            &mut self.epoch,
            false,
            args,
        )
        .await
        .unwrap()
        .value;
        self.base = value["observationId"].as_str().unwrap().to_owned();
        value
    }
    async fn delta(&mut self, fake: &Fake) -> Value {
        let base = self.base.clone();
        self.read(
            fake,
            json!({"mode": "diff", "deltaOnly": true, "baseObservationId": base}),
        )
        .await
    }
}

#[tokio::test]
async fn an_old_tree_is_read_once_in_the_ordinary_way() {
    // The rows are named by nearby text, so a driver diff would need a second, whole read.
    let fake = watched(vec![
        state(7, json!({"ax_revision": "obs.4"})),
        state(7, json!({"snapshot_id": "snap-2"})),
    ]);
    let mut d = Delta::new();
    d.read(&fake, json!({})).await;
    d.bound.diff_baseline = false;
    fake.now.fetch_add(1_000, Ordering::SeqCst);
    let value = d.delta(&fake).await;
    assert_eq!(value["basis"], "tree");
    let sent = fake.sent();
    assert_eq!(sent.len(), 2, "one read");
    assert!(
        sent[1]["if_ax_revision"] == "none" && sent[1].get("since").is_none(),
        "{}",
        sent[1]
    );
}

#[tokio::test]
async fn a_forged_or_mismatched_quiet_answer_is_not_believed() {
    for (key, wrong) in [
        ("window_id", json!(8)),
        ("snapshot_id", json!("snap-0")),
        ("ax_revision", json!("obs.5")),
        ("ax_unchanged", json!({"basis": "tree", "tree_age_ms": 1})),
    ] {
        let mut reply = unreported("obs.4");
        reply[key] = wrong;
        let fake = watched(vec![
            state(7, json!({"ax_revision": "obs.4"})),
            reply,
            state(7, json!({"snapshot_id": "snap-2"})),
        ]);
        let mut d = Delta::new();
        d.read(&fake, json!({})).await;
        let base = d.base.clone();
        let out = observe(
            &fake,
            &mut d.observations,
            &mut d.bound,
            &mut d.epoch,
            false,
            json!({"mode": "diff", "deltaOnly": true, "baseObservationId": base}),
        )
        .await;
        assert!(
            out.is_err() || out.unwrap().value["basis"] == "tree",
            "{key}"
        );
    }
}

//! Tests of the observe engine (cua::desktop::observe) against a scripted driver: the v1 read
//! paths DesktopObserveLatency.ts takes, end to end through rendering.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};

use async_trait::async_trait;
use serde_json::{Map, Value, json};

use super::bound::BoundWindow;
use super::observations::ScreenObservations;
use super::observe::{
    CHROMIUM_BACKGROUND_PAINT_FREEZE_HINT, ObserveCall, ObserveDeps, ObserveDriver,
    note_event_quiet, run_observe,
};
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
    fn with_windows_seq(self, seq: Vec<Value>) -> Self {
        *self.windows_seq.lock().unwrap() = seq.into();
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

#[tokio::test]
async fn numbered_empty_label_row_keeps_its_verified_handle() {
    let fake = Fake::new(vec![state(
        7,
        json!({
            "tree_markdown": "- [0] AXWindow \"Untitled\"\n  - [1] AXRow\n    - AXStaticText \"Example\"",
            "elements": [
                {"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Untitled"},
                {"element_index": 1, "element_token": "t1", "role": "AXRow", "label": ""}
            ]
        }),
    )]);
    let mut observations = ScreenObservations::default();
    let mut bound = BoundWindow::new(target(), 42, 7, "Synthetic".into());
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
    assert!(
        out.value["indexedText"]
            .as_str()
            .unwrap()
            .contains("[1] AXRow"),
        "{}",
        out.value
    );
    assert!(
        out.value["elements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["index"] == 1 && e["ref"].is_object())
    );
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

// The cell's listing is older than the read: a window that opened since still shows.
#[tokio::test]
async fn other_windows_are_not_limited_to_a_stale_cell_listing() {
    let fake = Fake::new(vec![state(7, json!({}))]).with_windows(front_modal_listing());
    let known = super::windows::parse_window_list(
        Some(&json!({"windows": [{"window_id": 7, "pid": 42, "title": "Untitled", "layer": 0}]})),
        42,
        None,
    )
    .unwrap();
    let mut observations = ScreenObservations::default();
    let mut bound = BoundWindow::new(target(), 42, 7, "Maps".into());
    let mut epoch = 1;
    let mut deps = ObserveDeps {
        observations: &mut observations,
        known_windows: Some(&known),
        epoch: &mut epoch,
    };
    let out = run_observe(&fake, &mut deps, &mut bound, &call(false), &args(json!({})))
        .await
        .unwrap();
    assert_eq!(
        out.value["otherWindows"][0],
        json!({"window_id": 55, "title": ""}),
        "{}",
        out.value
    );
}

#[tokio::test]
async fn a_whole_read_renders_v1_observation_and_keeps_its_state() {
    let fake = Fake::new(vec![state(7, json!({}))]);
    let mut observations = ScreenObservations::default();
    let mut bound = BoundWindow::new(target(), 42, 7, "TextEdit".into());
    let mut epoch = 1;
    let out = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({}),
    )
    .await
    .unwrap();
    let v = &out.value;
    assert_eq!(v["targetRef"], target(), "the cell's ref, copied verbatim");
    assert_eq!(v["mode"], "full");
    assert_eq!(v["complete"], true);
    assert_eq!(v["snapshot"], "snap-1");
    let elements = v["elements"].as_array().unwrap();
    assert_eq!(elements.len(), 4);
    assert_eq!(elements[2]["text"], "hello");
    // v1 actionName names only a custom name:...\ntarget: action; AXPress stays as written.
    assert_eq!(elements[3]["actions"], json!(["AXPress"]));
    // Frames are window points from the window's origin.
    assert_eq!(
        elements[3]["frame"],
        json!({"x": 20, "y": 5, "width": 30, "height": 20})
    );
    assert_eq!(elements[0]["ref"]["targetId"], "target_1");
    assert!(out.receipt.confirmed);
    assert!(out.image.is_none());
    let sent = fake.sent();
    assert_eq!(sent[0]["include_accessibility_tree"], true);
    assert_eq!(sent[0]["max_elements"], 4096);
    assert_eq!(sent[0]["tree_format"], "both");
    assert!(sent[0].get("since").is_none());
    let id = v["observationId"].as_str().unwrap();
    assert_eq!(bound.observation_id.as_deref(), Some(id));
    assert_eq!(bound.full_observation_id.as_deref(), Some(id));
    assert!(bound.diff_baseline);
    assert_eq!(bound.snapshot_id.as_deref(), Some("snap-1"));
    // The element refs resolve to the driver's tokens through the observation index.
    let r = &elements[2]["ref"];
    let token = observations
        .index
        .resolve_element(&super::observations::ElementRef {
            id: r["id"].as_str().unwrap().into(),
            target_id: "target_1".into(),
            observation_id: id.into(),
            surface_generation: 1,
        });
    assert_eq!(token, Some("t2"));
}

#[tokio::test]
async fn a_read_naming_another_window_retires_the_binding() {
    let fake = Fake::new(vec![state(8, json!({}))]);
    let mut observations = ScreenObservations::default();
    let mut bound = BoundWindow::new(target(), 42, 7, "TextEdit".into());
    let mut epoch = 1;
    let error = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({}),
    )
    .await
    .unwrap_err();
    assert_eq!(error.error.code, "stale_reference");
    assert!(error.evict_target);
    let fake = Fake::new(vec![state(
        7,
        json!({"degraded": true, "degraded_reason": "screen_locked: the screen is locked"}),
    )]);
    let error = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({}),
    )
    .await
    .unwrap_err();
    assert_eq!(error.error.code, "screen_locked");
    assert!(!error.evict_target);
}

#[tokio::test]
async fn an_oversized_tree_is_read_again_with_fewer_elements() {
    let fake = Fake::new(vec![
        json!({"code": "primitive_reply_too_large"}),
        state(7, json!({"truncated": true})),
    ]);
    let mut observations = ScreenObservations::default();
    let mut bound = BoundWindow::new(target(), 42, 7, "TextEdit".into());
    let mut epoch = 1;
    let out = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({}),
    )
    .await
    .unwrap();
    let sent = fake.sent();
    assert_eq!(sent[1]["max_elements"], 1024);
    assert_eq!(out.value["truncated"], true);
    let omitted = out.value["omitted"].as_array().unwrap();
    assert!(omitted.iter().any(|o| o["detail"]
        == "Read stopped at 1024 elements; observe({query:{name}}) searches up to 4,096."));
    assert!(!out.receipt.confirmed);
}

#[tokio::test]
async fn a_diff_read_uses_the_drivers_diff_and_falls_back_without_a_base() {
    let fake = Fake::new(vec![
        state(7, json!({})),
        state(
            7,
            json!({"since_status": "diff", "snapshot_id": "snap-2",
            "tree_diff": "since snap-1: 0 added\n~ [2] AXTextArea = \"hello world\""}),
        ),
    ]);
    let mut observations = ScreenObservations::default();
    let mut bound = BoundWindow::new(target(), 42, 7, "TextEdit".into());
    let mut epoch = 1;
    let first = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({}),
    )
    .await
    .unwrap();
    let base = first.value["observationId"].as_str().unwrap().to_owned();
    let out = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({"mode": "diff", "baseObservationId": base}),
    )
    .await
    .unwrap();
    assert_eq!(fake.sent()[1]["since"], "snap-1");
    assert_eq!(out.value["mode"], "diff");
    assert_eq!(out.value["baseObservationId"], base.as_str());
    let text = out.value["indexedText"].as_str().unwrap();
    assert!(
        text.starts_with("~ [2] AXTextArea = \"hello world\""),
        "{text}"
    );
    assert!(text.contains("other numbers unchanged"), "{text}");
    // A diff asked without a base reads whole and says why.
    let fake = Fake::new(vec![state(7, json!({}))]);
    let out = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({"mode": "diff", "baseObservationId": "gone"}),
    )
    .await
    .unwrap();
    assert!(fake.sent()[0].get("since").is_none());
    assert_eq!(out.value["mode"], "full");
    assert_eq!(out.value["resetReason"], "full read: observation expired");
}

#[tokio::test]
async fn a_sheet_read_follows_its_parent_and_raises_the_generation() {
    let fake = Fake::new(vec![
        state(
            7,
            json!({"degraded": true, "degraded_reason": "window_is_sheet", "sheet_of_window_id": 5}),
        ),
        state(
            5,
            json!({"window_bounds": {"x": 0, "y": 0, "width": 800, "height": 600}}),
        ),
    ]);
    let mut observations = ScreenObservations::default();
    let mut bound = BoundWindow::new(target(), 42, 7, "TextEdit".into());
    let mut epoch = 1;
    let out = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({}),
    )
    .await
    .unwrap();
    assert_eq!(fake.sent()[1]["window_id"], 5);
    assert_eq!(out.value["targetRef"]["generation"], 2);
    assert_eq!(out.value["targetRef"]["id"], "target_1");
    assert_eq!(out.value["scope"], "sheet 7 of window 5");
    assert_eq!(bound.window_id, 5);
    assert_eq!(bound.epoch, 2);
    assert_eq!(epoch, 2);
}

#[tokio::test]
async fn a_screenshot_returns_its_metadata_and_the_picture_apart() {
    let mut fake = Fake::new(vec![state(
        7,
        json!({
            "screenshot_width": 800, "screenshot_height": 600, "snapshot_id": "snap-9",
            "window_bounds": {"x": 100, "y": 50, "width": 400, "height": 300}, "screenshot_scale": 2
        }),
    )]);
    fake.image = Some(SizedImage {
        mime_type: "image/jpeg".into(),
        data_base64: "QUJD".into(),
        width: 800,
        height: 600,
    });
    let mut observations = ScreenObservations::default();
    let mut bound = BoundWindow::new(target(), 42, 7, "TextEdit".into());
    let mut epoch = 1;
    let out = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        true,
        json!({}),
    )
    .await
    .unwrap();
    let sent = fake.sent();
    assert_eq!(sent[0]["include_screenshot"], true);
    assert_eq!(sent[0]["screenshot_fit"], "model");
    let (picture, metadata) = out.image.expect("a picture");
    assert_eq!(picture.data_base64, "QUJD");
    assert_eq!(out.value["imageRef"], metadata["imageRef"]);
    assert!(
        out.value.get("bytes").is_none(),
        "the bytes never travel in the value"
    );
    assert_eq!(out.value["pixelWidth"], 800);
    assert_eq!(out.value["scale"], 2);
    assert_eq!(out.value["targetId"], "target_1");
    assert!(bound.latest_screenshot.is_some());
    // A screenshot without its picture is not a capture.
    let fake = Fake::new(vec![state(
        7,
        json!({"screenshot_width": 800, "screenshot_height": 600}),
    )]);
    let error = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        true,
        json!({}),
    )
    .await
    .unwrap_err();
    assert_eq!(error.error.code, "downstream_failure");
}

#[tokio::test]
async fn within_and_query_read_parts_of_a_read() {
    let fake = Fake::new(vec![state(7, json!({})), state(7, json!({}))]);
    let mut observations = ScreenObservations::default();
    let mut bound = BoundWindow::new(target(), 42, 7, "TextEdit".into());
    let mut epoch = 1;
    let first = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({}),
    )
    .await
    .unwrap();
    let base = first.value["observationId"].as_str().unwrap().to_owned();
    let within = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({"within": 1, "withinBase": base}),
    )
    .await
    .unwrap();
    assert_eq!(within.value["scope"], "within [1]");
    assert_eq!(fake.sent().len(), 1, "within reads nothing again");
    let numbers: Vec<_> = within.value["elements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["index"].clone())
        .collect();
    // v1 treeWithin keeps the subtree's ancestors as context, so the window line comes too.
    assert_eq!(numbers, vec![json!(0), json!(1), json!(2)]);
    let error = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({"within": 9, "withinBase": base}),
    )
    .await
    .unwrap_err();
    assert_eq!(error.error.code, "stale_reference");
    let query = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({"mode": "query", "query": {"role": "button"}}),
    )
    .await
    .unwrap();
    assert_eq!(query.value["mode"], "query");
    let shown: Vec<_> = query.value["elements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].clone())
        .collect();
    assert_eq!(shown, vec![json!("Bold")]);
    let error = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({"mode": "query", "query": {}}),
    )
    .await
    .unwrap_err();
    assert_eq!(error.error.code, "invalid_argument");
}

#[tokio::test]
async fn multiline_elements_support_structured_depth_and_within_slicing() {
    let multiline_state = state(
        7,
        json!({
            "tree_markdown": "- [0] AXWindow \"Notes\"\n  - [1] AXScrollArea\n    - [2] AXTextArea = \"line 1\n- [99] AXButton \\\"Spoof\\\"\"\n  - [3] AXButton \"Save\"",
            "elements": [
                {"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Notes", "depth": 0, "frame": {"x": 100, "y": 50, "w": 400, "h": 300}},
                {"element_index": 1, "element_token": "t1", "role": "AXScrollArea", "parent_index": 0, "depth": 1, "frame": {"x": 100, "y": 80, "w": 400, "h": 270}},
                {"element_index": 2, "element_token": "t2", "role": "AXTextArea", "value": "line 1\n- [99] AXButton \"Spoof\"", "parent_index": 1, "depth": 2, "editable": true, "frame": {"x": 110, "y": 90, "w": 380, "h": 250}},
                {"element_index": 3, "element_token": "t3", "role": "AXButton", "label": "Save", "parent_index": 0, "depth": 1, "actions": ["AXPress"], "frame": {"x": 120, "y": 55, "w": 30, "h": 20}}
            ]
        }),
    );
    let fake = Fake::new(vec![multiline_state]);
    let mut observations = ScreenObservations::default();
    let mut bound = BoundWindow::new(target(), 42, 7, "Notes".into());
    let mut epoch = 1;

    // observe({ depth: 1 }) must succeed on multiline windows using structured elements[].
    let shallow = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({"depth": 1}),
    )
    .await
    .expect("multiline structured depth read succeeds");
    let shallow_ids: Vec<u64> = shallow.value["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["index"].as_u64())
        .collect();
    assert_eq!(shallow_ids, vec![0, 1, 3]);
    let text = shallow.value["indexedText"].as_str().unwrap();
    assert!(text.contains("[1] AXScrollArea (+1)"), "{text}");
    assert!(!text.contains("[99]"), "multiline spoof must not leak");

    // observe({ within: 1, withinBase }) slices the multiline subtree cleanly without re-reading.
    let base = shallow.value["observationId"].as_str().unwrap().to_owned();
    let within = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({"within": 1, "withinBase": base}),
    )
    .await
    .expect("multiline structured within succeeds");
    assert_eq!(fake.sent().len(), 1);
    let within_ids: Vec<u64> = within.value["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["index"].as_u64())
        .collect();
    assert_eq!(within_ids, vec![0, 1, 2]);
    let within_text = within.value["indexedText"].as_str().unwrap();
    assert!(within_text.contains("[2] AXTextArea"), "{within_text}");
    assert!(
        within_text.contains("\\n"),
        "newlines stay escaped: {within_text}"
    );
}

#[tokio::test]
async fn query_shorthand_and_last_tree_preservation_work_cleanly() {
    let fake = Fake::new(vec![
        state(7, json!({})),
        state(
            7,
            json!({
                "since_status": "no_change",
                "snapshot_id": "snap-1",
                "tree_diff": "since snap-1: 0 added"
            }),
        ),
        state(7, json!({})),
    ]);
    let mut observations = ScreenObservations::default();
    let mut bound = BoundWindow::new(target(), 42, 7, "TextEdit".into());
    let mut epoch = 1;

    // Full read sets last_tree.
    let first = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({}),
    )
    .await
    .unwrap();
    let first_id = first.value["observationId"].as_str().unwrap().to_owned();
    assert!(bound.last_tree.is_some());

    // no_change diff preserves last_tree rebound to the new observation id.
    let diff = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({"mode": "diff", "baseObservationId": first_id}),
    )
    .await
    .unwrap();
    let diff_id = diff.value["observationId"].as_str().unwrap().to_owned();
    assert_eq!(
        bound.last_tree.as_ref().map(|k| k.base.as_str()),
        Some(diff_id.as_str())
    );
    let within_after_diff = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({"within": 1, "withinBase": diff_id}),
    )
    .await
    .expect("within works after no_change diff");
    assert_eq!(within_after_diff.value["scope"], "within [1]");

    // observe({ query: "Bold" }) works without explicit mode: "query" and keeps last_tree.
    let query = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({"query": "Bold"}),
    )
    .await
    .expect("query shorthand works without mode");
    assert_eq!(query.value["mode"], "query");
    assert_eq!(query.value["elements"].as_array().unwrap().len(), 1);
    assert_eq!(query.value["elements"][0]["name"], "Bold");
    assert!(bound.last_tree.is_some());
}

#[tokio::test]
async fn chromium_ax_web_area_surfaces_background_paint_freeze_hint_when_occluded_or_frozen() {
    let mut fake = Fake::new(vec![
        // 1. Tree read on an occluded Chromium/Electron AXWebArea window emits warning.
        json!({
            "pid": 42,
            "window_id": 7,
            "window_title": "Electron App",
            "window_bounds": {"x": 0, "y": 0, "width": 400, "height": 300},
            "is_occluded": true,
            "tree_markdown": "- [0] AXWindow \"Electron App\"\n  - [1] AXWebArea\n    - [2] AXButton \"Run\"",
            "elements_complete": true,
            "snapshot_id": "snap-e1",
            "elements": [
                {"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Electron App"},
                {"element_index": 1, "element_token": "t1", "parent_index": 0, "role": "AXWebArea"},
                {"element_index": 2, "element_token": "t2", "parent_index": 1, "role": "AXButton", "label": "Run"}
            ]
        }),
        // 2. First screenshot (not occluded, no prior hash) -> no freeze hint yet.
        json!({
            "pid": 42,
            "window_id": 7,
            "window_bounds": {"x": 0, "y": 0, "width": 400, "height": 300},
            "screenshot_width": 400,
            "screenshot_height": 300,
            "snapshot_id": "snap-e1"
        }),
        // 3. Second identical screenshot right after input on AXWebArea window.
        json!({
            "pid": 42,
            "window_id": 7,
            "window_bounds": {"x": 0, "y": 0, "width": 400, "height": 300},
            "screenshot_width": 400,
            "screenshot_height": 300,
            "snapshot_id": "snap-e1"
        }),
        // 4. Third screenshot, of the window behind another one.
        json!({
            "pid": 42,
            "window_id": 7,
            "is_occluded": true,
            "window_bounds": {"x": 0, "y": 0, "width": 400, "height": 300},
            "screenshot_width": 400,
            "screenshot_height": 300,
            "snapshot_id": "snap-e1"
        }),
    ]);
    fake.image = Some(SizedImage {
        mime_type: "image/png".into(),
        data_base64: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAAEklEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==".into(),
        width: 400,
        height: 300,
    });
    let mut observations = ScreenObservations::default();
    let mut bound = BoundWindow::new(target(), 42, 7, "Electron".into());
    let mut epoch = 1;

    let tree_res = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({}),
    )
    .await
    .expect("tree read");
    assert!(bound.has_ax_web_area);
    let warnings = tree_res.value["warnings"]
        .as_array()
        .expect("warnings array");
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str() == Some(CHROMIUM_BACKGROUND_PAINT_FREEZE_HINT)),
        "occluded AXWebArea read should include paint-freeze hint: {warnings:?}"
    );

    let shot1 = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        true,
        json!({}),
    )
    .await
    .expect("first shot");
    assert!(
        shot1.value.get("hint").is_none(),
        "first non-occluded shot should not emit freeze hint"
    );

    // Simulate the real post-input state (`gate.rs` sets settle + timestamps + pending freeze
    // check) before taking the next identical screenshot.
    let input_at = fake.now_ms();
    bound.needs_settle_before_capture = true;
    bound.input_driven_at = Some(input_at);
    bound.last_input_at = Some(input_at);
    bound.pending_paint_freeze_check = true;
    // The input's own settle leaves nothing behind that the third shot could take for a new input.
    note_event_quiet(&mut bound, 90);
    let shot2 = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        true,
        json!({}),
    )
    .await
    .expect("second shot");
    // The read itself compares no pictures: nothing is redacted yet. The same-picture hint is given
    // where the redacted picture is handed out (engine/shot_ingest_tests.rs).
    assert!(shot2.value.get("hint").is_none());
    assert!(bound.last_screenshot_hash.is_none());
    assert!(
        bound.pending_paint_freeze_check,
        "the input is still waiting for the picture that is handed out"
    );

    // An occluded web window is still flagged by the read.
    let shot3 = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        true,
        json!({}),
    )
    .await
    .expect("third shot");
    assert_eq!(
        shot3.value.get("hint").and_then(Value::as_str),
        Some(CHROMIUM_BACKGROUND_PAINT_FREEZE_HINT)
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
async fn cua_n1_appkit_order_out_fade_polls_until_authoritative_closure() {
    let fading = json!({
        "windows": [
            {"window_id": 7, "pid": 42, "title": "Open", "is_on_screen": true, "layer": 0, "panel_candidate": true, "bounds": {"x": 0, "y": 0, "width": 500, "height": 400}},
            {"window_id": 99, "pid": 42, "title": "Untitled", "is_on_screen": true, "layer": 0, "bounds": {"x": 100, "y": 50, "width": 600, "height": 400}}
        ]
    });
    let closed = json!({
        "windows": [
            {"window_id": 99, "pid": 42, "title": "Untitled", "is_on_screen": true, "layer": 0, "bounds": {"x": 100, "y": 50, "width": 600, "height": 400}}
        ]
    });
    // 1. Implicit handle: first poll still sees window 7 on-screen (fading), second poll confirms
    // window 7 closed -> cleanly rebinds to window 99.
    let fake_implicit = Fake::new(vec![cua_n1_ghost_state(), state(99, json!({}))])
        .with_windows_seq(vec![fading.clone(), closed.clone()]);
    let (mut obs, mut bound_implicit) = (ScreenObservations::default(), cua_n1_bound(false));
    let out = observe(
        &fake_implicit,
        &mut obs,
        &mut bound_implicit,
        &mut 1,
        false,
        json!({"diff": false}),
    )
    .await
    .expect("fading panel closing to single sibling must rebind after authoritative closure");
    assert_eq!(bound_implicit.window_id, 99);
    assert_eq!(out.value["windowReplaced"]["fromWindowId"], 7);
    assert_eq!(out.value["windowReplaced"]["toWindowId"], 99);

    // 2. Explicit handle: same fade sequence fails closed with window_gone once closure confirmed.
    let fake_explicit =
        Fake::new(vec![cua_n1_ghost_state()]).with_windows_seq(vec![fading, closed]);
    let mut bound_explicit = cua_n1_bound(true);
    let err = observe(
        &fake_explicit,
        &mut obs,
        &mut bound_explicit,
        &mut 1,
        false,
        json!({"diff": false}),
    )
    .await
    .expect_err("explicit windowId must fail closed once closure confirmed");
    assert_eq!(err.error.detail.as_deref(), Some("window_gone"));
    assert!(err.evict_target);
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

#[tokio::test]
async fn d11_freshly_bound_recently_mutated_sole_window_polls_fade_to_window_gone() {
    let fading_sole = json!({
        "windows": [
            {"window_id": 7, "pid": 42, "title": "Untitled", "is_on_screen": true, "layer": 0, "bounds": {"x": 0, "y": 0, "width": 500, "height": 400}}
        ]
    });
    let closed_none = json!({ "windows": [] });
    // Freshly bound sole window (no prior observe / no AX / not a panel / no sibling) that was
    // just mutated (`needs_settle_before_capture = true`, `input_driven_at = Some(now)`):
    // `settle_capture_if_needed` must not erase recent-input evidence before the ghost-fade poll.
    let fake_mutated = Fake::new(vec![cua_n1_ghost_state()])
        .with_windows_seq(vec![fading_sole.clone(), closed_none.clone()]);
    let (mut obs, mut bound) = (ScreenObservations::default(), cua_n1_bound(false));
    let now = fake_mutated.now_ms();
    bound.needs_settle_before_capture = true;
    bound.input_driven_at = Some(now);
    bound.last_input_at = Some(now);
    let err = observe(
        &fake_mutated,
        &mut obs,
        &mut bound,
        &mut 1,
        false,
        json!({"diff": false}),
    )
    .await
    .expect_err("recently mutated sole fading window must poll to authoritative window_gone");
    assert_eq!(err.error.detail.as_deref(), Some("window_gone"));
    assert!(err.evict_target);

    // Untouched sole non-AX canvas window (`input_driven_at == None`, no prior AX, no sibling)
    // must NOT poll (0ms overhead, stays NotGhost on first list_windows sample).
    let fake_canvas =
        Fake::new(vec![cua_n1_ghost_state()]).with_windows_seq(vec![fading_sole, closed_none]);
    let mut canvas_bound = cua_n1_bound(false);
    observe(
        &fake_canvas,
        &mut obs,
        &mut canvas_bound,
        &mut 1,
        false,
        json!({"diff": false}),
    )
    .await
    .expect("untouched sole non-AX canvas must not sleep-poll");
    assert_eq!(canvas_bound.window_id, 7);
}

#[tokio::test]
async fn observe_forwards_query_role_pushdown_and_include_ocr_flags() {
    let oversized = json!({"code": "primitive_reply_too_large"});
    let role_matched = state(
        7,
        json!({
            "tree_markdown": "- [1] AXButton \"Save\"",
            "elements": [
                {"element_index": 1, "element_token": "tok-1", "role": "AXButton", "label": "Save", "depth": 0}
            ],
            "elements_complete": true
        }),
    );
    let fake = Fake::new(vec![oversized, role_matched.clone()]);
    let (mut obs, mut bound) = (ScreenObservations::default(), cua_n1_bound(false));
    observe(
        &fake,
        &mut obs,
        &mut bound,
        &mut 1,
        false,
        json!({"query": {"role": "button"}, "include_ocr": true}),
    )
    .await
    .expect("oversized role-only query pushes query_role to driver");
    let calls = fake.sent();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["include_ocr"], json!(true));
    assert!(calls[0].get("query_role").is_none());
    assert_eq!(calls[1]["query_role"], json!("button"));
    assert!(bound.read_partial, "the driver filtered the read");
    assert_eq!(calls[1]["include_ocr"], json!(true));

    // Explicit top-level query_role and include_ocr: false reach the first read directly.
    let fake_direct = Fake::new(vec![role_matched]);
    observe(
        &fake_direct,
        &mut obs,
        &mut bound,
        &mut 1,
        false,
        json!({"query_role": "AXButton", "include_ocr": false}),
    )
    .await
    .expect("explicit query_role and include_ocr");
    let direct_calls = fake_direct.sent();
    assert_eq!(direct_calls.len(), 1);
    assert_eq!(direct_calls[0]["query_role"], json!("AXButton"));
    assert!(bound.read_partial, "the first read was filtered");
    assert_eq!(direct_calls[0]["include_ocr"], json!(false));

    // Invalid include_ocr type or disagreeing aliases fail closed with invalid_argument.
    let fake_bad = Fake::new(vec![]);
    for bad in [
        json!({"include_ocr": "yes"}),
        json!({"include_ocr": null, "includeOcr": "yes"}),
        json!({"include_ocr": false, "includeOcr": true}),
    ] {
        let err = observe(&fake_bad, &mut obs, &mut bound, &mut 1, false, bad.clone())
            .await
            .expect_err("invalid or disagreeing include_ocr must fail");
        assert_eq!(err.error.code, "invalid_argument", "{bad}");
    }
}

#[tokio::test]
async fn degraded_empty_tree_guidance_is_specific_and_actionable() {
    for (reason, degraded, empty, warn) in [
        ("ax_tree_empty: no children", true, true, true),
        ("chromium_ax_warmup_not_ready", true, true, true),
        ("Electron accessibility warmup not ready", true, true, true),
        ("other", true, true, false),
        ("ax_tree_empty", false, true, false),
        ("ax_tree_empty", true, false, false),
    ] {
        let mut reply = state(7, json!({"degraded":degraded, "degraded_reason":reason}));
        if empty {
            reply["elements"] = json!([]);
            reply["tree_markdown"] = json!("");
        }
        let out = observe(
            &Fake::new(vec![reply]).with_windows(front_modal_listing()),
            &mut ScreenObservations::default(),
            &mut BoundWindow::new(target(), 42, 7, "electron.exe".into()),
            &mut 1,
            false,
            json!({}),
        )
        .await
        .unwrap();
        let warnings = out.value["warnings"].to_string();
        assert_eq!(
            warnings.contains("app.observe()") && warnings.contains("app.screenshot()"),
            warn,
            "{reason}: {warnings}"
        );
    }
}

#[tokio::test]
async fn missing_window_diagnostic_names_the_bound_window() {
    for code in ["window_id_not_found", "window_gone", "WindowNotFound"] {
        let mut fake = Fake::new(vec![
            json!({"effect":"refused","code":code,"message":"window_id: 999"}),
        ]);
        fake.read_error = true;
        let err = observe(
            &fake,
            &mut ScreenObservations::default(),
            &mut BoundWindow::new(target(), 42, 7123, "electron.exe".into()),
            &mut 1,
            false,
            json!({}),
        )
        .await
        .unwrap_err();
        assert_eq!(err.error.detail.as_deref(), Some("window_gone"));
        assert!(
            err.error.next_step.contains("window_id: 7123"),
            "{code}: {}",
            err.error.next_step
        );
        assert!(!err.error.next_step.contains("999"));
    }
}

/// A repeated read whose driver sends the whole tree again: Linux and Windows drivers have no diff,
/// and any driver may have lost the snapshot.
#[tokio::test]
async fn a_whole_tree_for_a_diff_request_is_compared_with_the_tree_the_agent_saw() {
    let changed = |snapshot: &str| {
        let mut next = state(7, json!({"snapshot_id": snapshot}));
        next["tree_markdown"] = json!(TREE.replace("hello", "goodbye"));
        next["elements"][2]["value"] = json!("goodbye");
        next
    };
    let mut lost = changed("snap-3");
    lost["since_status"] = json!("unknown_snapshot");
    let fake = Fake::new(vec![
        state(7, json!({})),
        changed("snap-2"),
        lost,
        changed("snap-4"),
        changed("snap-5"),
    ]);
    let mut observations = ScreenObservations::default();
    let mut bound = BoundWindow::new(target(), 42, 7, "TextEdit".into());
    let mut epoch = 1;
    let mut base = String::new();
    let mut read = async |bound: &mut BoundWindow, diff: bool| {
        let args = if diff {
            json!({"mode": "diff", "baseObservationId": base})
        } else {
            json!({})
        };
        let value = observe(&fake, &mut observations, bound, &mut epoch, false, args)
            .await
            .unwrap()
            .value;
        base = value["observationId"].as_str().unwrap().to_owned();
        value
    };
    let returned = |bound: &mut BoundWindow, value: &Value| {
        let cell = json!({"text": value["indexedText"]});
        bound.shown_tree.as_mut().unwrap().note_shown(&cell);
    };
    let first = read(&mut bound, false).await;
    returned(&mut bound, &first);
    let first_id = first["observationId"].as_str().unwrap();

    let second = read(&mut bound, true).await;
    assert_eq!(second["mode"], "diff", "{second}");
    assert_eq!(second["baseObservationId"], first_id);
    assert_eq!(second["baseSnapshotId"], "snap-1");
    assert_eq!(second["snapshot"], "snap-2");
    assert_eq!(
        second["delta"],
        json!({"added": 0, "changed": 1, "removed": 0})
    );
    assert_eq!(
        second["indexedText"],
        format!(
            "~ [2] AXTextArea = \"goodbye\"\nother numbers unchanged since {first_id}; observe({{diff:false}}) lists every current number"
        )
    );
    // Every element is still there to act on.
    assert_eq!(second["elements"].as_array().unwrap().len(), 4);

    // The diff itself was never returned, so its tree is no base: the next read is whole.
    let third = read(&mut bound, true).await;
    assert_eq!(third["mode"], "full");
    assert_eq!(third["resetReason"], "full read: snapshot expired");
    assert!(third.get("delta").is_none());
    returned(&mut bound, &third);
    let fourth = read(&mut bound, true).await;
    assert_eq!(fourth["mode"], "diff");
    assert!(
        fourth["indexedText"]
            .as_str()
            .unwrap()
            .starts_with("no change since ")
    );
    returned(&mut bound, &fourth);
    // diff: false always reads whole.
    assert_eq!(read(&mut bound, false).await["mode"], "full");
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
async fn a_read_the_helper_answers_changes_nothing_the_host_kept() {
    let fake = watched(vec![
        state(7, json!({"ax_revision": "obs.4"})),
        unreported("obs.4"),
        unreported("obs.4"),
    ]);
    let mut d = Delta::new();
    let first = d.read(&fake, json!({})).await;
    assert_eq!(first["axRevision"], "obs.4");
    assert_eq!(fake.sent()[0]["if_ax_revision"], "none");
    let lists = fake.list_deadlines.lock().unwrap().len();
    let kept = (
        d.bound.snapshot_id.clone(),
        d.bound.rows.clone(),
        d.bound.full_rows.clone(),
        d.bound.elements_by_token.is_some(),
    );
    for _ in 0..2 {
        let fast = d.delta(&fake).await;
        assert_eq!(fast["observationId"], first["observationId"]);
        assert_eq!(
            (&fast["unchanged"], &fast["basis"], &fast["treeAgeMs"]),
            (&json!(true), &json!("notifications"), &json!(40))
        );
        assert_eq!(
            fast["nodeDelta"],
            json!({"added": [], "changed": [], "removed": []})
        );
        assert!(fast.get("elements").is_none() && fast.get("indexedText").is_none());
    }
    let sent = fake.sent();
    assert_eq!(
        (&sent[2]["since"], &sent[2]["if_ax_revision"]),
        (&json!("snap-1"), &json!("obs.4"))
    );
    assert_eq!(
        fake.list_deadlines.lock().unwrap().len(),
        lists,
        "no window listing"
    );
    assert_eq!(
        kept,
        (
            d.bound.snapshot_id.clone(),
            d.bound.rows.clone(),
            d.bound.full_rows.clone(),
            d.bound.elements_by_token.is_some()
        )
    );
    // The kept tree still serves a subtree of the same read, with nothing sent.
    let base = d.base.clone();
    d.read(&fake, json!({"within": 1, "withinBase": base}))
        .await;
    assert_eq!(fake.sent().len(), 3);
}

#[tokio::test]
async fn a_revision_is_offered_only_for_an_untouched_window() {
    type Change = fn(&mut Delta);
    let cases: [(&str, Change); 6] = [
        ("input", |d| d.bound.frames_outdated = true),
        ("web content", |d| d.bound.has_ax_web_area = true),
        ("a sheet", |d| d.bound.sheet_origin_window_id = Some(9)),
        ("another base", |d| d.base = "someone-else".into()),
        ("a retired revision", |d| d.bound.ax_revision = None),
        // Counted against another window, so this window's own guard does not know of it.
        ("a person's input", |d| d.bound.read_person_inputs = Some(7)),
    ];
    for (why, change) in cases {
        let fake = watched(vec![
            state(7, json!({"ax_revision": "obs.4"})),
            state(7, json!({"snapshot_id": "snap-2"})),
            state(7, json!({"snapshot_id": "snap-3"})),
        ])
        .with_windows(json!({"windows": [{"window_id": 7, "pid": 42, "title": "Untitled"}]}));
        let mut d = Delta::new();
        d.read(&fake, json!({})).await;
        change(&mut d);
        let value = d.delta(&fake).await;
        assert_ne!(value["basis"], "notifications", "{why}");
        assert!(
            fake.sent()
                .iter()
                .all(|sent| sent.get("if_ax_revision").is_none_or(|r| r == "none")),
            "{why}"
        );
    }
    // A person used the window, and an ordinary diff: neither offers a revision.
    for (notifications_ok, args) in [
        (false, json!({"mode": "diff", "deltaOnly": true})),
        (true, json!({"mode": "diff"})),
    ] {
        let fake = watched(vec![
            state(7, json!({"ax_revision": "obs.4"})),
            state(7, json!({"snapshot_id": "snap-2", "ax_revision": "obs.5"})),
        ]);
        let mut d = Delta::new();
        d.read(&fake, json!({})).await;
        let mut args = args;
        args["baseObservationId"] = json!(d.base);
        let out = run_observe(
            &fake,
            &mut ObserveDeps {
                observations: &mut d.observations,
                known_windows: None,
                epoch: &mut d.epoch,
            },
            &mut d.bound,
            &ObserveCall {
                notifications_ok,
                ..call(false)
            },
            args.as_object().unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(fake.sent()[1]["if_ax_revision"], "none");
        assert_eq!(out.value["axRevision"], "obs.5");
    }
}

/// The driver's text leaves out toggles and tabs, so it cannot tell that one changed unreported.
#[tokio::test]
async fn a_window_with_toggles_or_tabs_is_always_read_and_compared_here() {
    let settings = |snapshot: &str, wifi: &str, general: bool| {
        state(
            7,
            json!({
                "snapshot_id": snapshot,
                "ax_revision": "obs.4",
                "tree_markdown": "- [0] AXWindow \"Untitled\"\n  - [1] AXCheckBox \"Wi-Fi\"\n  - [2] AXRadioButton \"General\"",
                "elements": [
                    {"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Untitled"},
                    {"element_index": 1, "element_token": "t1", "role": "AXCheckBox", "label": "Wi-Fi", "value": wifi},
                    {"element_index": 2, "element_token": "t2", "role": "AXRadioButton", "label": "General", "selected": general},
                ],
            }),
        )
    };
    let fake = watched(vec![
        settings("snap-1", "1", true),
        settings("snap-2", "0", true),
        settings("snap-3", "0", false),
        settings("snap-4", "0", false),
    ]);
    let mut d = Delta::new();
    d.read(&fake, json!({})).await;
    let toggled = d.delta(&fake).await;
    assert_eq!(toggled["unchanged"], json!(false), "{toggled}");
    assert_eq!(toggled["nodeDelta"]["changed"][0]["index"], 1);
    assert_eq!(toggled["nodeDelta"]["changed"][0]["toggleState"], "off");
    let tab = d.delta(&fake).await;
    assert_eq!(tab["nodeDelta"]["changed"][0]["index"], 2, "{tab}");
    assert_eq!(tab["nodeDelta"]["changed"][0]["selected"], json!(false));
    let still = d.delta(&fake).await;
    assert_eq!(
        (&still["unchanged"], &still["basis"]),
        (&json!(true), &json!("tree"))
    );
    assert!(
        fake.sent()
            .iter()
            .all(|sent| sent["if_ax_revision"] == "none" && sent.get("since").is_none())
    );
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

/// Whatever the window's size and the share that changed, a delta fits where a plain read fits.
#[tokio::test]
async fn delta_answers_stay_inside_the_reply_limit() {
    for (rows, changed) in [
        (40, 20),
        (120, 50),
        (251, 60),
        (400, 90),
        (600, 150),
        (900, 190),
    ] {
        let window = |tag: &str, snapshot: &str| {
            let name = |i: usize| {
                if i.is_multiple_of(rows / changed) {
                    format!("{tag} row {i} with a longer label")
                } else {
                    format!("row {i} with a longer label")
                }
            };
            let elements: Vec<Value> = (0..rows).map(|i| json!({"element_index": i, "element_token": format!("{snapshot}:{i}"), "role": "AXButton", "label": name(i), "frame": {"x": 100, "y": 50, "w": 40, "h": 30}})).collect();
            let tree: Vec<String> = (0..rows)
                .map(|i| format!("- [{i}] AXButton \"{}\"", name(i)))
                .collect();
            state(
                7,
                json!({"snapshot_id": snapshot, "elements": elements, "tree_markdown": tree.join("\n")}),
            )
        };
        let fake = watched(vec![window("old", "snap-1"), window("new", "snap-2")]);
        let mut d = Delta::new();
        d.read(&fake, json!({})).await;
        let value = d.delta(&fake).await;
        let bytes = serde_json::to_vec(&value).unwrap().len();
        assert!(
            bytes <= call(false).return_bytes,
            "{rows}/{changed}: {bytes} bytes"
        );
        assert_eq!(value["unchanged"], false);
        assert!(
            value.get("nodeDelta").is_some() || value["resetReason"].is_string(),
            "{rows}/{changed}"
        );
    }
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

#[tokio::test]
async fn a_delta_after_an_action_lists_nodes_on_either_diff() {
    let edited = |extra: Value| {
        let mut next = state(7, json!({"snapshot_id": "snap-2", "ax_revision": "obs.6"}));
        next["elements"][2]["value"] = json!("goodbye");
        next["tree_markdown"] = json!(TREE.replace("hello", "goodbye"));
        next.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        next
    };
    // The driver's own diff, and a whole tree the host compares. The first tree was never shown.
    for reply in [
        edited(
            json!({"since_status": "diff", "tree_markdown": "", "tree_diff": "since snap-1: 0 added, 1 changed\n~ [2] AXTextArea = \"goodbye\""}),
        ),
        edited(json!({})),
    ] {
        let fake = watched(vec![state(7, json!({"ax_revision": "obs.4"})), reply]);
        let mut d = Delta::new();
        d.read(&fake, json!({})).await;
        d.bound.frames_outdated = true;
        let value = d.delta(&fake).await;
        assert_eq!(value["unchanged"], false, "{value}");
        assert_eq!(value["basis"], "tree");
        assert_eq!(value["axRevision"], "obs.6");
        assert_eq!(value["nodeDelta"]["changed"][0]["index"], 2, "{value}");
        assert_eq!(value["nodeDelta"]["changed"][0]["text"], "goodbye");
        assert_eq!(value["nodeDelta"]["added"], json!([]));
        assert_eq!(value["elements"].as_array().unwrap().len(), 4);
    }
}

#[tokio::test]
async fn without_a_watching_helper_the_host_compares_and_sends_no_parameter() {
    let fake = Fake::new(vec![
        state(7, json!({})),
        state(7, json!({"snapshot_id": "snap-2"})),
    ]);
    let mut d = Delta::new();
    d.read(&fake, json!({})).await;
    let value = d.delta(&fake).await;
    assert_eq!(
        (&value["unchanged"], &value["basis"]),
        (&json!(true), &json!("tree"))
    );
    assert!(value.get("axRevision").is_none());
    assert!(
        fake.sent()
            .iter()
            .all(|sent| sent.get("if_ax_revision").is_none())
    );
    let none = Fake::new(vec![state(7, json!({}))]);
    let first = Delta::new()
        .read(&none, json!({"mode": "diff", "deltaOnly": true}))
        .await;
    assert_eq!(
        (&first["mode"], &first["unchanged"]),
        (&json!("full"), &json!(false))
    );
    assert!(first["resetReason"].is_string() && first.get("nodeDelta").is_none());
}

#[tokio::test]
async fn a_switch_someone_turned_off_is_shown_off_in_the_next_diff() {
    let settings = |snapshot: &str, wifi: (&str, bool), general: bool| {
        let states = if wifi.1 {
            json!(["checked", "selected"])
        } else {
            json!([])
        };
        state(
            7,
            json!({
                "snapshot_id": snapshot,
                // The driver's text names no toggle state and no selected tab.
                "tree_markdown": "- [0] AXWindow \"Untitled\"\n  - [1] AXCheckBox \"Wi-Fi\"\n  - [2] AXRadioButton \"General\"\n  - [3] AXRadioButton \"Advanced\"",
                "elements": [
                    {"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Untitled", "title": "Untitled"},
                    {"element_index": 1, "element_token": "t1", "role": "AXCheckBox", "label": "Wi-Fi", "title": "Wi-Fi", "value": wifi.0, "states": states, "selected": wifi.1, "parent_index": 0},
                    {"element_index": 2, "element_token": "t2", "role": "AXRadioButton", "subrole": "AXTabButton", "label": "General", "title": "General", "selected": general, "parent_index": 0},
                    {"element_index": 3, "element_token": "t3", "role": "AXRadioButton", "subrole": "AXTabButton", "label": "Advanced", "title": "Advanced", "selected": !general, "parent_index": 0},
                ],
            }),
        )
    };
    let fake = Fake::new(vec![
        settings("snap-1", ("1", true), true),
        settings("snap-2", ("0", false), true),
        settings("snap-3", ("0", false), true),
        settings("snap-4", ("0", false), false),
    ]);
    let mut observations = ScreenObservations::default();
    let mut bound = BoundWindow::new(target(), 42, 7, "TextEdit".into());
    let mut epoch = 1;
    let first = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({}),
    )
    .await
    .unwrap()
    .value;
    assert_eq!(
        first["indexedText"],
        "- [0] AXWindow \"Untitled\"\n  - [1] AXCheckBox \"Wi-Fi\" [on]\n  - [2] AXRadioButton \"General\" [selected]\n  - [3] AXRadioButton \"Advanced\""
    );
    let shown = |bound: &mut BoundWindow, value: &Value| {
        let cell = json!({"text": value["indexedText"]});
        if let Some(tree) = bound.shown_tree.as_mut() {
            tree.note_shown(&cell);
        }
    };
    shown(&mut bound, &first);
    let base = first["observationId"].clone();
    let second = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({"mode": "diff", "baseObservationId": base}),
    )
    .await
    .unwrap()
    .value;
    // Asked for its diff, the driver would answer "no change" here.
    assert!(
        fake.sent
            .lock()
            .unwrap()
            .iter()
            .all(|sent| !sent.to_string().contains("\"since\""))
    );
    assert_eq!(second["mode"], "diff", "{second}");
    let text = second["indexedText"].as_str().unwrap();
    assert!(
        text.starts_with("~ [1] AXCheckBox \"Wi-Fi\" [off]\n"),
        "{text}"
    );
    assert!(!text.contains("[on]"), "{text}");

    let third = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({}),
    )
    .await
    .unwrap()
    .value;
    shown(&mut bound, &third);
    let base = third["observationId"].clone();
    let fourth = observe(
        &fake,
        &mut observations,
        &mut bound,
        &mut epoch,
        false,
        json!({"mode": "diff", "baseObservationId": base}),
    )
    .await
    .unwrap()
    .value;
    // Most of this small window changed, so it comes back whole, with the mark on the other tab.
    let text = fourth["indexedText"].as_str().unwrap();
    assert!(text.contains("AXRadioButton \"General\"\n"), "{text}");
    assert!(
        text.contains("AXRadioButton \"Advanced\" [selected]"),
        "{text}"
    );
}

/// A read right after an input waits out the rest of the fixed 60 ms, unless the window's own events
/// already showed it quiet for 80 ms.
#[tokio::test]
async fn event_quiet_stands_in_for_the_wait_after_an_input() {
    for (quiet, waited) in [(None, 60), (Some(79), 60), (Some(80), 0)] {
        let fake = Fake::new(vec![state(7, json!({}))]);
        let (mut observations, mut bound) = (ScreenObservations::default(), cua_n1_bound(false));
        let before = fake.now_ms();
        bound.needs_settle_before_capture = true;
        bound.input_driven_at = Some(before);
        if let Some(quiet) = quiet {
            note_event_quiet(&mut bound, quiet);
        }
        observe(
            &fake,
            &mut observations,
            &mut bound,
            &mut 1,
            false,
            json!({}),
        )
        .await
        .expect("read");
        assert_eq!(fake.now_ms() - before, waited, "observed quiet {quiet:?}");
        assert!(!bound.needs_settle_before_capture);
    }
}

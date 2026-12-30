//! A page of a cut read carries the window title its rows were read under, so the host's privacy
//! check judges a page by the window it came from, never by a staler listing.

use async_trait::async_trait;
use serde_json::{Map, Value, json};

use super::bound::BoundWindow;
use super::observations::ScreenObservations;
use super::observe::{ObserveCall, ObserveDeps, ObserveDriver, run_observe};
use crate::cua::driver::EnvelopeReply;
use crate::cua::screen_error::ScreenRunError;

const PRIVATE_TITLE: &str = "Account — Private Browsing";

/// Answers every read with one large private-window tree.
struct PrivateTree;

fn private_tree(rows: usize) -> Value {
    let mut elements = vec![json!({
        "element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Inbox",
        "frame": {"x": 0, "y": 0, "w": 400, "h": 300}
    })];
    let mut lines = vec!["- [0] AXWindow \"Inbox\"".to_owned()];
    for i in 1..rows {
        elements.push(json!({
            "element_index": i, "parent_index": 0, "element_token": format!("t{i}"),
            "role": "AXButton", "label": format!("Save {i}"), "actions": ["AXPress"],
            "frame": {"x": 20, "y": 20 + (i % 250), "w": 40, "h": 1}
        }));
        lines.push(format!("  - [{i}] AXButton \"Save {i}\""));
    }
    json!({
        "pid": 42, "window_id": 7, "window_title": PRIVATE_TITLE, "snapshot_id": "snap-1",
        "window_bounds": {"x": 0, "y": 0, "width": 400, "height": 300},
        "tree_markdown": lines.join("\n"), "elements_complete": true, "elements": elements
    })
}

fn settled(structured: Value) -> EnvelopeReply {
    EnvelopeReply {
        envelope: json!({"status": "settled", "result": {"content": [], "structuredContent": structured, "isError": false}}),
        images: Vec::new(),
    }
}

#[async_trait]
impl ObserveDriver for PrivateTree {
    async fn read(
        &self,
        _bound: &mut BoundWindow,
        _args: Value,
        _deadline_ms: i64,
    ) -> Result<EnvelopeReply, Box<ScreenRunError>> {
        Ok(settled(private_tree(400)))
    }
    async fn list_windows(
        &self,
        _pid: u64,
        _deadline_ms: i64,
    ) -> Result<EnvelopeReply, Box<ScreenRunError>> {
        Ok(settled(json!({"windows": []})))
    }
    fn now_ms(&self) -> i64 {
        1_000
    }
    async fn sleep_ms(&self, _ms: i64) {}
}

fn call() -> ObserveCall {
    ObserveCall {
        capture: false,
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

fn args(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

#[tokio::test]
async fn a_page_carries_the_title_its_read_saw() {
    let target = json!({"kind": "app", "environmentId": "thread", "runId": "run", "turnId": "turn", "id": "target_1", "generation": 1});
    let mut observations = ScreenObservations::default();
    let mut bound = BoundWindow::new(target, 42, 7, "Safari".into());
    let mut epoch = 1;
    let mut deps = ObserveDeps {
        observations: &mut observations,
        known_windows: None,
        epoch: &mut epoch,
        secure_fields: &mut Default::default(),
    };
    let whole = run_observe(
        &PrivateTree,
        &mut deps,
        &mut bound,
        &call(),
        &args(json!({})),
    )
    .await
    .expect("whole read");
    assert_eq!(whole.window_title.as_deref(), Some(PRIVATE_TITLE));
    assert!(bound.pages.is_some(), "the read must be cut and keep pages");
    let page = run_observe(
        &PrivateTree,
        &mut deps,
        &mut bound,
        &call(),
        &args(json!({"after": 0})),
    )
    .await
    .expect("page of the cut read");
    assert!(
        page.value["elements"]
            .as_array()
            .is_some_and(|els| !els.is_empty()),
        "the page serves rows"
    );
    assert_eq!(
        page.window_title.as_deref(),
        Some(PRIVATE_TITLE),
        "a page must carry the title of the read its rows came from"
    );
}

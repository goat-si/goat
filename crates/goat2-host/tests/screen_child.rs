// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use goat2_host::screen::{
    child::{CellRequest, ScreenChild},
    goat_port::CellMode,
};
use serde_json::json;
use std::{path::PathBuf, time::Duration};

fn binary() -> PathBuf {
    goat2_host::screen::test_support::ensure_helper()
}

#[tokio::test]
async fn real_child_runs_reuses_state_and_refuses_targets() {
    let mut child = ScreenChild::spawn(&binary()).await.unwrap();
    let result = child
        .run(CellRequest {
            brain_deadline: None,
            binding_hints: goat2_host::screen::ScreenBindingHints::empty(),
            upload_roots: &[],
            run_id: "run",
            turn_id: "turn",
            cell_id: "one",
            code: "return 1+1",
            reset: false,
            limits: json!({}),
            wall_ms: 10_000,
            mode: CellMode::Screen,
            code_ctx: None,
        })
        .await
        .unwrap();
    assert_eq!(result["value"], 2);
    child
        .run(CellRequest {
            brain_deadline: None,
            binding_hints: goat2_host::screen::ScreenBindingHints::empty(),
            upload_roots: &[],
            run_id: "run",
            turn_id: "turn",
            cell_id: "two",
            code: "return screen.state.answer=42",
            reset: false,
            limits: json!({}),
            wall_ms: 10_000,
            mode: CellMode::Screen,
            code_ctx: None,
        })
        .await
        .unwrap();
    let result = child
        .run(CellRequest {
            brain_deadline: None,
            binding_hints: goat2_host::screen::ScreenBindingHints::empty(),
            upload_roots: &[],
            run_id: "run2",
            turn_id: "turn2",
            cell_id: "three",
            code: "return screen.state.answer",
            reset: false,
            limits: json!({}),
            wall_ms: 10_000,
            mode: CellMode::Screen,
            code_ctx: None,
        })
        .await
        .unwrap();
    assert_eq!(result["value"], 42);
    let result = child
        .run(CellRequest {
            brain_deadline: None,
            binding_hints: goat2_host::screen::ScreenBindingHints::empty(),
            upload_roots: &[],
            run_id: "run2",
            turn_id: "turn2",
            cell_id: "four",
            code: "return await screen.listTabs()",
            reset: false,
            limits: json!({}),
            wall_ms: 10_000,
            mode: CellMode::Screen,
            code_ctx: None,
        })
        .await
        .unwrap();
    assert_eq!(result["status"], "failed", "{result}");
    // A bare child runs with the deny-all browser policy (#4625): agent tab calls are refused
    // before any browser is looked up.
    assert_eq!(result["error"]["code"], "browser_disabled");
    assert_eq!(
        result["error"]["message"],
        "Agent browser access is turned off on this host; nothing was sent."
    );
    assert_eq!(result["error"]["effectStarted"], false);
    assert_eq!(result["error"]["nothingSent"], true);
    child.kill().await;
}

#[tokio::test]
async fn real_child_stops_an_infinite_loop_at_deadline() {
    // spawn returns only after ready; the cell deadline is armed afterward.
    let mut child = ScreenChild::spawn(&binary()).await.unwrap();
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        child.run(CellRequest {
            brain_deadline: None,
            binding_hints: goat2_host::screen::ScreenBindingHints::empty(),
            upload_roots: &[],
            run_id: "run",
            turn_id: "turn",
            cell_id: "loop",
            code: "while(true) {}",
            reset: false,
            limits: json!({}),
            wall_ms: 500,
            mode: CellMode::Screen,
            code_ctx: None,
        }),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result["status"], "deadline", "{result}");
    child.kill().await;
}

use goat2_host::screen::child::{CellRequest, ScreenChild};
use serde_json::json;
use std::{
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn binary() -> PathBuf {
    std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(format!("goat2-screen-cell{}", std::env::consts::EXE_SUFFIX))
}

fn deadline(ms: u64) -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        + ms
}

#[tokio::test]
async fn real_child_runs_reuses_state_and_refuses_targets() {
    let mut child = ScreenChild::spawn(&binary()).await.unwrap();
    let result = child
        .run(CellRequest {
            run_id: "run",
            turn_id: "turn",
            cell_id: "one",
            code: "1+1",
            reset: false,
            limits: json!({}),
            deadline_ms: deadline(10_000),
        })
        .await
        .unwrap();
    assert_eq!(result["value"], 2);
    child
        .run(CellRequest {
            run_id: "run",
            turn_id: "turn",
            cell_id: "two",
            code: "screen.state.answer=42",
            reset: false,
            limits: json!({}),
            deadline_ms: deadline(10_000),
        })
        .await
        .unwrap();
    let result = child
        .run(CellRequest {
            run_id: "run2",
            turn_id: "turn2",
            cell_id: "three",
            code: "screen.state.answer",
            reset: false,
            limits: json!({}),
            deadline_ms: deadline(10_000),
        })
        .await
        .unwrap();
    assert_eq!(result["value"], 42);
    let result = child
        .run(CellRequest {
            run_id: "run2",
            turn_id: "turn2",
            cell_id: "four",
            code: "await screen.listTabs()",
            reset: false,
            limits: json!({}),
            deadline_ms: deadline(10_000),
        })
        .await
        .unwrap();
    assert_eq!(result["status"], "failed", "{result}");
    assert_eq!(
        result["error"]["message"],
        "screen targets are not connected yet"
    );
    assert_eq!(result["error"]["effectStarted"], false);
    child.kill().await;
}

#[tokio::test]
async fn real_child_stops_an_infinite_loop_at_deadline() {
    // spawn returns only after ready; the cell deadline is armed afterward.
    let mut child = ScreenChild::spawn(&binary()).await.unwrap();
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        child.run(CellRequest {
            run_id: "run",
            turn_id: "turn",
            cell_id: "loop",
            code: "while(true) {}",
            reset: false,
            limits: json!({}),
            deadline_ms: deadline(500),
        }),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result["status"], "deadline", "{result}");
    child.kill().await;
}

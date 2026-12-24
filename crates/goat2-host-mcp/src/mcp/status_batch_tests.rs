use std::sync::Mutex;

use goat2_contracts::ThreadId;

use super::*;

fn breaker(threshold: usize) -> circuit_breaker::McpCircuitBreaker {
    circuit_breaker::McpCircuitBreaker::new(circuit_breaker::CircuitBreakerConfig {
        failure_threshold: threshold,
        ..Default::default()
    })
    .unwrap()
}

fn many(items: &[(&str, Option<&str>)]) -> Vec<api::ThreadStatusArgs> {
    items
        .iter()
        .map(|(id, host)| api::ThreadStatusArgs {
            thread_id: ThreadId::from(*id),
            host: host.map(str::to_owned),
        })
        .collect()
}

fn value(result: SurfaceResult) -> Value {
    match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("{other:?}"),
    }
}

/// A machine that never answers costs its own rows and one round of waiting, wherever its threads are named.
#[tokio::test(start_paused = true)]
async fn a_silent_machine_costs_only_its_rows() {
    let silent: Vec<String> = (0..40).map(|i| format!("silent-{i}")).collect();
    let mut asked: Vec<(&str, Option<&str>)> = Vec::new();
    asked.extend(silent.iter().map(|id| (id.as_str(), Some("down"))));
    asked.extend([("up-1", Some("up")), ("here", None)]);
    let read = |args: Value| async move {
        if args["threadId"].as_str().unwrap().starts_with("silent") {
            std::future::pending::<()>().await;
        }
        SurfaceResult::ok(json!({"threadId": args["threadId"], "phase": "idle"}))
    };
    let started = Instant::now();
    let got = value(run(&breaker(1000), many(&asked), read).await);
    assert!(started.elapsed() < EACH * 2, "{:?}", started.elapsed());
    assert_eq!((&got["returned"], &got["failed"]), (&json!(2), &json!(40)));
    let rows = got["threads"].as_array().unwrap();
    assert_eq!(rows[39]["error"]["reason"], "timeout");
    assert_eq!(rows[39]["error"]["retryable"], true);
    assert_eq!(rows[40]["phase"], "idle");
    assert_eq!(rows[41]["phase"], "idle");

    // Without named machines the silent threads cannot be told apart, and the others are still read.
    let mut asked: Vec<(&str, Option<&str>)> =
        silent.iter().map(|id| (id.as_str(), None)).collect();
    asked.push(("here", None));
    let started = Instant::now();
    let got = value(run(&breaker(1000), many(&asked), read).await);
    assert!(started.elapsed() <= WHOLE, "{:?}", started.elapsed());
    assert_eq!(got["threads"][40]["phase"], "idle", "{got}");
}

/// A batch counts once for a machine's breaker, however many of its threads failed; when the breaker opens,
/// it is for that machine only and nothing more is read there.
#[tokio::test]
async fn a_failing_machine_counts_once_per_batch() {
    let breaker = breaker(2);
    let reached = Mutex::new(Vec::new());
    let read = |args: Value| {
        let id = args["threadId"].as_str().unwrap().to_owned();
        reached.lock().unwrap().push(id);
        async move {
            if args["host"] == "down" {
                SurfaceResult::err(ErrorCode::Unavailable, "peer_unreachable", "down", true)
            } else {
                SurfaceResult::ok(json!({"threadId": args["threadId"]}))
            }
        }
    };
    let down = Some("down");
    let first = many(&[("a1", down), ("a2", down), ("a3", down)]);
    let _ = run(&breaker, first, read).await;
    let _ = run(&breaker, many(&[("b1", down), ("b2", down)]), read).await;
    assert!(reached.lock().unwrap().contains(&"b1".to_owned()));
    let last = many(&[("c1", down), ("c2", down), ("u1", Some("up")), ("l1", None)]);
    let got = value(run(&breaker, last, read).await);
    assert_eq!(
        (&got["returned"], &got["failed"]),
        (&json!(2), &json!(2)),
        "{got}"
    );
    assert!(!reached.lock().unwrap().iter().any(|id| id.starts_with('c')));
    assert_eq!(
        got["threads"][0]["error"]["reason"], "circuit_open",
        "{got}"
    );
    assert_eq!(got["threads"][0]["host"], "down");
}

/// A machine that hangs is a failure to its breaker as one that refuses is.
#[tokio::test(start_paused = true)]
async fn a_hung_machine_opens_its_breaker() {
    let breaker = breaker(1);
    let hang = |_| std::future::pending::<SurfaceResult>();
    let _ = run(&breaker, many(&[("a", Some("hung"))]), hang).await;
    let got = value(run(&breaker, many(&[("b", Some("hung"))]), hang).await);
    assert_eq!(
        got["threads"][0]["error"]["reason"], "circuit_open",
        "{got}"
    );
}

#[tokio::test]
async fn rows_are_shortened_and_fifty_fit_the_default_cap() {
    let ids: Vec<String> = (0..50).map(|i| format!("thr_{i:032}")).collect();
    let asked: Vec<(&str, Option<&str>)> = ids.iter().map(|id| (id.as_str(), None)).collect();
    let result = run(&breaker(5), many(&asked), |args| async move {
        SurfaceResult::ok(json!({
            "threadId": args["threadId"], "title": "Lane G3: coordinator ergonomics", "phase": "running",
            "status": "running", "busy": true, "activeRunId": format!("run_{:032}", 1), "needsYou": false,
            "lastActivityAt": "2026-12-24T15:19:13.069Z", "lastExcerpt": "\u{ac00}".repeat(280),
            "link": format!("[Lane G3: coordinator ergonomics](goat-thread://v1/{})", args["threadId"]),
        }))
    })
    .await;
    let bytes = serde_json::to_vec(&result).unwrap().len();
    eprintln!("thread.status for 50 threads: {bytes} bytes");
    assert!(bytes <= outbound::DEFAULT_MCP_RESULT_MAX_BYTES, "{bytes}");
    let row = &value(result)["threads"][0];
    assert!(row.get("link").is_none());
    assert_eq!(
        row["lastExcerpt"].as_str().unwrap().chars().count(),
        EXCERPT_CHARS + 1
    );
}

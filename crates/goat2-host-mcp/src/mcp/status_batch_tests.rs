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

/// Machines that never answer cost their own rows, the call ends at its limit and what was read stays.
#[tokio::test(start_paused = true)]
async fn a_silent_machine_costs_only_its_rows() {
    let mut asked = vec![("a", None)];
    let silent: Vec<String> = (0..40).map(|i| format!("silent-{i}")).collect();
    asked.extend(silent.iter().map(|id| (id.as_str(), None)));
    asked.push(("z", None));
    let started = Instant::now();
    let got = value(
        run(&breaker(1000), many(&asked), |args| async move {
            if args["threadId"].as_str().unwrap().starts_with("silent") {
                std::future::pending::<()>().await;
            }
            SurfaceResult::ok(json!({"threadId": args["threadId"], "phase": "idle"}))
        })
        .await,
    );
    assert!(started.elapsed() <= WHOLE, "{:?}", started.elapsed());
    let rows = got["threads"].as_array().unwrap();
    assert_eq!(rows.len(), 42);
    assert_eq!(rows[0]["phase"], "idle");
    assert_eq!(rows[1]["error"]["reason"], "timeout");
    assert_eq!(rows[1]["error"]["retryable"], true);
    assert_eq!(
        got["failed"].as_u64().unwrap() + got["returned"].as_u64().unwrap(),
        42
    );
}

/// Each machine has its own breaker, and it opens for that machine only.
#[tokio::test]
async fn a_failing_machine_opens_its_own_breaker() {
    let breaker = breaker(2);
    let reached = Mutex::new(Vec::new());
    let read = |args: Value| {
        reached
            .lock()
            .unwrap()
            .push(args["threadId"].as_str().unwrap().to_owned());
        async move {
            if args["host"] == "down" {
                SurfaceResult::err(ErrorCode::Unavailable, "peer_unreachable", "down", true)
            } else {
                SurfaceResult::ok(json!({"threadId": args["threadId"]}))
            }
        }
    };
    for id in ["d1", "d2", "d3"] {
        let _ = run(&breaker, many(&[(id, Some("down"))]), read).await;
    }
    let got = value(
        run(
            &breaker,
            many(&[("d4", Some("down")), ("u1", Some("up")), ("l1", None)]),
            read,
        )
        .await,
    );
    assert_eq!(got["returned"], 2, "{got}");
    assert!(!reached.lock().unwrap().contains(&"d4".to_owned()), "{got}");
    assert_eq!(got["threads"][0]["host"], "down");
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

//! thread.status with threadIds: every item is its own authorized read through McpHost::thread_status.

use super::*;

async fn status(url: &str, token: &str, args: Value) -> Value {
    call(
        url,
        token,
        "goat_call",
        json!({"path": "thread.status", "args": args}),
    )
    .await
}

#[tokio::test]
async fn each_thread_of_a_batch_is_read_on_its_own_and_answered_in_order() {
    let (url, host) = serve().await;
    let got = status(
        &url,
        "good",
        json!({"threadIds": [
            "batch-b",
            {"threadId": "batch-a", "host": "peer-a"},
            "batch-private",
            "batch-b",
            {"threadId": "batch-c"}
        ], "host": "peer-b"}),
    )
    .await;
    assert_eq!(got["status"], "ok", "{got}");
    let value = &got["value"];
    let ids: Vec<_> = value["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["threadId"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["batch-b", "batch-a", "batch-private", "batch-c"]);
    assert_eq!(
        (&value["returned"], &value["failed"]),
        (&json!(3), &json!(1))
    );
    let mut reads = host.status_reads.lock().unwrap().clone();
    reads.sort();
    let me = reads[0].0.clone();
    let read = |id: &str, at: &str| (me.clone(), id.to_owned(), Some(at.to_owned()));
    assert_eq!(
        reads,
        [
            read("batch-a", "peer-a"),
            read("batch-b", "peer-b"),
            read("batch-c", "peer-b"),
            read("batch-private", "peer-b"),
        ]
    );
}

/// A refused thread answers with the refusal of the single form and nothing else about the thread.
#[tokio::test]
async fn a_refused_thread_shows_nothing_but_the_refusal() {
    let (url, _) = serve().await;
    let alone = status(&url, "good", json!({"threadId": "batch-private"})).await;
    let got = status(
        &url,
        "good",
        json!({"threadIds": ["batch-private", "batch-a"]}),
    )
    .await;
    let row = &got["value"]["threads"][0];
    let mut keys: Vec<_> = row.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["error", "threadId"], "{row}");
    for key in ["code", "reason", "message", "retryable"] {
        assert_eq!(row["error"][key], alone["error"][key], "{key}");
    }
    assert_eq!(got["value"]["threads"][1]["title"], "Title of batch-a");
}

#[tokio::test]
async fn a_batch_is_bounded_and_takes_one_form_at_a_time() {
    let (url, host) = serve().await;
    let ids = |n: usize| (0..n).map(|i| format!("batch-{i}")).collect::<Vec<_>>();
    for bad in [
        json!({}),
        json!({"host": "peer-b"}),
        json!({"threadIds": []}),
        json!({"threadIds": ids(51)}),
        json!({"threadId": "batch-a", "threadIds": ["batch-b"]}),
        json!({"threadIds": "batch-a"}),
        json!({"threadIds": [7]}),
        json!({"threadIds": [" "]}),
        json!({"threadIds": [{"host": "peer-b"}]}),
        json!({"threadIds": [{"threadId": "batch-a", "caller": "x"}]}),
    ] {
        let got = status(&url, "good", bad.clone()).await;
        assert_eq!(got["error"]["reason"], "invalid_params", "{bad}: {got}");
    }
    assert!(host.status_reads.lock().unwrap().is_empty());
    let got = status(&url, "good", json!({"threadIds": ids(50)})).await;
    assert_eq!(got["value"]["returned"], 50, "{got}");
    // The single form answers as before: the thread itself, not a list.
    let one = status(&url, "good", json!({"threadId": "batch-a"})).await;
    assert_eq!(one["value"]["title"], "Title of batch-a");
    assert!(one["value"].get("threads").is_none());
}

/// An outside client needs the read scope for a batch as for one thread, and each read still runs as
/// that client.
#[tokio::test]
async fn a_batch_runs_as_the_outside_client_that_asked() {
    let (url, host) = serve().await;
    let grant = |id: &str, scopes: &[&str]| crate::auth::ClientTokenGrant {
        token_id: id.to_owned(),
        label: "Outside".to_owned(),
        mode: crate::auth::ClientTokenMode::ReadOnly,
        scopes: scopes.iter().map(|s| (*s).to_owned()).collect(),
    };
    let token = |name: &str| format!("{}_{}", "goat_mcp", name);
    let (reader, other) = (
        token("StatusBatchReader567890abcdef1234"),
        token("StatusBatchOther4567890abcdef1234"),
    );
    {
        let mut tokens = host.outside_tokens.lock().unwrap();
        tokens.insert(
            reader.clone(),
            grant("tok_reader", &[crate::auth::SCOPE_ORCHESTRATION_READ]),
        );
        tokens.insert(
            other.clone(),
            grant("tok_other", &[crate::auth::SCOPE_MEMORY_READ]),
        );
    }
    let args = json!({"threadIds": ["batch-a", "batch-b"]});
    let refused = status(&url, &other, args.clone()).await;
    assert_eq!(refused["error"]["reason"], "capability_denied", "{refused}");
    assert!(host.status_reads.lock().unwrap().is_empty());
    let got = status(&url, &reader, args).await;
    assert_eq!(got["value"]["returned"], 2, "{got}");
    let reads = host.status_reads.lock().unwrap().clone();
    assert!(
        reads.iter().all(|r| r.0 == "client:tok_reader"),
        "{reads:?}"
    );
}

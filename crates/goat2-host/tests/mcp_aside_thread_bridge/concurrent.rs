//! Many Aside turns at once, each with its own calls over one client token.

use std::sync::Arc;

use futures_util::StreamExt as _;
use goat2_contracts::ThreadId;
use goat2_host::auth::ClientTokenMode;
use goat2_host::screen::test_support::ensure_helper;
use serde_json::{Value, json};

use super::rig::{Answer, Rig};

/// A parent has at most 32 running children, whatever engine runs them.
const WORKERS_PER_PARENT: usize = 25;
/// Calls on their way at the same time. All the turns run at once.
const CALLS_AT_ONCE: usize = 48;

/// One turn's calls, the way its agent makes them. Each result has to name this turn's thread. A worker reports to its
/// parent and starts no children. A thread of its own starts some and has nobody to report to.
async fn calls_of(rig: &Rig, token: &str, thread: &ThreadId, n: usize) {
    let id = rig.goat_turn(thread);
    let is_worker = n.is_multiple_of(2);
    let ok = |answer: Answer, path: &str| {
        assert!(answer.notes.is_empty(), "{n} {path}: {:?}", answer.notes);
        assert_eq!(answer.value["status"], "ok", "{n} {path}: {}", answer.value);
        answer.value["value"].clone()
    };
    let named = async |path: &str, args: Value| {
        let arguments = json!({ "path": path, "args": args, "goatTurn": id });
        ok(rig.tool(token, "goat_call", arguments, &[]).await, path)
    };
    let cell = async |tool: &str, code: String| {
        let arguments = json!({ "code": code, "goatTurn": id });
        ok(rig.tool(token, tool, arguments, &[]).await, tool)
    };
    let is_child = |id: &Value| {
        let child = ThreadId::from(id.as_str().expect("a child"));
        let card = rig.host.store().card(&child).unwrap();
        assert_eq!(&card.parent.expect("its parent").thread_id, thread, "{n}");
    };
    named("provider.list", json!({ "compact": true })).await;
    if is_worker {
        let script = format!(
            r#"return await goat.call("thread.report_result", {{ outcome: "succeeded", summary: "cell {n}" }});"#
        );
        cell("goat_run", script).await;
        assert_eq!(rig.reported(thread), Some(format!("cell {n}")));
        let answer = json!({ "outcome": "succeeded", "summary": format!("turn {n}") });
        named("thread.report_result", answer).await;
        assert_eq!(rig.reported(thread), Some(format!("turn {n}")));
    } else {
        // Every thread uses the same keys, as agents do: a key belongs to its thread.
        let target = r#"{ "providerInstanceId": "codex", "model": "test-model" }"#;
        let task = json!({ "task": "look", "clientRequestId": "same-key",
            "target": serde_json::from_str::<Value>(target).unwrap() });
        is_child(&named("task.create", task).await["childThreadId"]);
        let script = format!(
            r#"return await goat.call("task.create", {{ task: "look", clientRequestId: "same-cell-key", target: {target} }});"#
        );
        let ran = cell("goat_run", script).await;
        let text = ran.to_string();
        let child = text
            .split("childThreadId")
            .nth(1)
            .expect("a child in the result");
        let start = child.find("thr_").expect("its id");
        is_child(&json!(child[start..start + 36]));
        let launch = json!({ "title": format!("launched-{n}"), "runtimeMode": "full-access",
            "clientRequestId": "same-key" });
        let launched = named("thread.launch", launch).await;
        let launched = ThreadId::from(launched["threadId"].as_str().unwrap());
        let card = rig.host.store().card(&launched).unwrap();
        let by = card.launched_by.expect("launched by a thread");
        assert_eq!(by.thread_id.as_str(), thread.as_str(), "{n}");
    }
    let screen = cell("goat_screen_run", "1 + 1".to_owned()).await;
    assert_eq!(
        screen["runId"].as_str(),
        rig.active_run(thread).as_deref(),
        "{n}"
    );
}

async fn each_turn_calls_as_its_own_thread(turns: usize, accounts: &[&str]) {
    let _helper = ensure_helper();
    let rig = Arc::new(Rig::new().await);
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    for account in accounts {
        rig.set_account(account, "shareActiveThreadMcp", Some("true"))
            .await;
    }
    let mut parents = Vec::new();
    for n in 0..turns.div_ceil(WORKERS_PER_PARENT) {
        parents.push(rig.start("codex", &format!("parent-{n}")).await);
    }
    let start = async |n: usize| {
        let (account, key) = (accounts[n % accounts.len()], format!("turn-{n}"));
        let thread = if n.is_multiple_of(2) {
            let parent = &parents[n / WORKERS_PER_PARENT];
            rig.worker_of(parent, account, &key).await
        } else {
            rig.start(account, &key).await
        };
        let card = rig.host.store().card(&thread).unwrap();
        assert_eq!(card.engine.provider_instance_id.as_str(), account);
        thread
    };
    let threads: Vec<ThreadId> = (futures_util::stream::iter(0..turns).map(start))
        .buffered(CALLS_AT_ONCE)
        .collect()
        .await;
    let running = threads.iter().filter(|id| rig.active_run(id).is_some());
    assert_eq!(running.count(), turns, "all turns run at once");
    futures_util::stream::iter(threads.iter().enumerate())
        .for_each_concurrent(CALLS_AT_ONCE, |(n, thread)| {
            calls_of(&rig, &token, thread, n)
        })
        .await;
    for (n, thread) in threads.iter().enumerate().step_by(2) {
        assert_eq!(rig.reported(thread), Some(format!("turn {n}")));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_turns_of_one_account() {
    each_turn_calls_as_its_own_thread(2, &["aside"]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn eight_turns_of_one_account() {
    each_turn_calls_as_its_own_thread(8, &["aside"]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn eight_turns_of_three_accounts() {
    each_turn_calls_as_its_own_thread(8, &["aside", "aside-2", "aside-3"]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "takes minutes: run it with -- --ignored thousand"]
async fn a_thousand_turns_of_one_account() {
    each_turn_calls_as_its_own_thread(1000, &["aside"]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "takes minutes: run it with -- --ignored thousand"]
async fn a_thousand_turns_of_three_accounts() {
    each_turn_calls_as_its_own_thread(1000, &["aside", "aside-2", "aside-3"]).await;
}

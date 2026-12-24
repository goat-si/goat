//! The wait conditions both browsers must answer alike (testdata/wait_cases.json). The Desktop browser runs
//! the same cases in apps/desktop/src/screen/ScreenTabWaitContract.test.ts.

use super::test_support::*;
use serde_json::{Value, json};
use std::sync::Arc;

const CASES: &str = include_str!("testdata/wait_cases.json");

// The slow request hands its worker's other tasks on before it sleeps. A plain sleep could hold up the opening of the tab
// until the request had ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn waits_answer_the_shared_cases() {
    let Some(port) = port_or_skip() else { return };
    let contract: Value = serde_json::from_str(CASES).unwrap();
    let pages = contract["pages"].clone();
    let slow = contract["slowPath"].as_str().unwrap().to_owned();
    let slow_ms = contract["slowMs"].as_u64().unwrap();
    let server = Server::start(Arc::new(move |path: &str| {
        if path == slow {
            tokio::task::block_in_place(|| {
                // discipline-allow: test-fixed-sleep the open request itself is what networkIdle must wait for
                std::thread::sleep(std::time::Duration::from_millis(slow_ms));
            });
        }
        let body = pages[path].as_str().unwrap_or("done").to_owned();
        ("text/html".to_owned(), Vec::new(), body)
    }))
    .await;
    let mut form = None;
    let mut wrong = Vec::new();
    for case in contract["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let url = server.url(case["page"].as_str().unwrap());
        let fresh = case["fresh"] == true;
        let tab = match form.clone().filter(|_| !fresh) {
            Some(tab) => tab,
            None => open(&port, &url).await,
        };
        let timeout = case["timeoutMs"].as_u64().unwrap_or(400);
        let mut ops = vec![json!({"op": "wait_for", "timeoutMs": timeout})];
        if case["waitOnly"] != true {
            ops.push(json!({"op": "verify_state"}));
        }
        for mut request in ops {
            request["tabRef"] = tab.clone();
            request["condition"] = case["condition"].clone();
            let answer = ok_parts(send(&port, request.clone()).await).1.unwrap();
            let reason_ok = request["op"] != "wait_for"
                || case["reason"].is_null()
                || answer["reason"] == case["reason"];
            if answer["met"] != case["met"] || !reason_ok {
                wrong.push(format!("{name} ({}): {answer}", request["op"]));
            }
        }
        if fresh {
            ok_parts(send(&port, json!({"op": "close", "tabRef": tab})).await);
        } else {
            form = Some(tab);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    port.shutdown().await;
}

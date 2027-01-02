use super::super::tests::{open_page, run_op, selector};
use crate::direct_cdp::test_support::*;
use goat2_contracts::screen_relay::ScreenTabOutcome;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::Instant;

/// Says what goes down and up, and whether all of it was held. Each press also asks the server.
const PAGE: &str = r#"<!doctype html><button id="b">Hold</button>
<button id="asks" onmousedown="animate([], 400).finished.then(() => confirm())">Ask</button><button id="twice" onclick="confirm()">Twice</button><p><span id="out"></span><span id="all">all held</span></p><script>
const at = {}, log = (text) => out.textContent += text + ' ';
for (const kind of ['mouse', 'key']) {
  addEventListener(kind + 'down', (e) => { const name = e.key ?? kind; at[name] = performance.now(); log('+' + name); fetch('/' + name); });
  addEventListener(kind + 'up', (e) => { const name = e.key ?? kind; log('-' + name); if (performance.now() - at[name] < 390) all.textContent = ''; });
}</script>"#;

/// A held input is one press and one release, and the release comes however the call ends.
#[tokio::test]
async fn a_held_input_is_always_let_go() {
    let Some(port) = port_or_skip() else { return };
    let (server, tab) = open_page(&port, PAGE).await;
    let run = async |op: Value| run_op(&port, &tab, op).await;
    let pressed = async |path: &str, times: usize| {
        let count = || server.hits().iter().filter(|(hit, _)| hit == path).count();
        assert!(eventually(|| async { count() >= times }).await, "{path}");
    };
    let saw = async |log: &str| assert!(read_until(&port, &tab, log).await, "{log}");
    let hold = |id: &str, ms: u64| json!({"op": "click", "target": selector(id), "holdMs": ms});
    let keys = |key: &str, ms: u64| json!({"op": "press_key", "key": key, "modifiers": ["shift"], "holdMs": ms});
    ok_parts(run(hold("#b", 400)).await);
    ok_parts(run(keys("ArrowRight", 400)).await);
    saw("+mouse -mouse +Shift +ArrowRight -ArrowRight -Shift all held").await;
    for (key, value) in [("holdMs", 0), ("holdMs", 10_001), ("count", 2)] {
        let mut op = hold("#b", 400);
        op[key] = json!(value);
        assert_eq!(refusal(run(op).await), "params_not_allowed");
    }
    let mut late = hold("#b", 3_000);
    late["tabRef"] = tab.clone();
    let soon = Instant::now() + Duration::from_secs(3);
    assert_eq!(refusal(send_by(&port, late, soon).await), "expired");
    // The caller is gone in the middle of a hold.
    tokio::select! {
        held = run(keys("a", 9_000)) => panic!("{held:?}"),
        () = pressed("/a", 1) => {}
    }
    saw("+a -a -Shift").await;
    // A dialog ends the hold, and the release reaches the page after it. A press it kept back gets no release.
    let began = Instant::now();
    let twice = json!({"op": "click", "target": selector("#twice"), "count": 2});
    for op in [twice, hold("#asks", 9_000)] {
        ok_parts(run(op).await);
        ok_parts(run(json!({"op": "dialog", "accept": false})).await);
    }
    saw("-Shift +mouse -mouse +mouse -mouse").await;
    // A person who wants the tab does not wait for the hold.
    ok_parts(run(json!({"op": "observe"})).await);
    let take = async {
        pressed("/mouse", 4).await;
        run(json!({"op": "human_take_control"})).await
    };
    let (held, taken) = tokio::join!(run(hold("#b", 9_000)), take);
    assert!(matches!(held, ScreenTabOutcome::Unknown { .. }), "{held:?}");
    ok_parts(taken);
    assert!(began.elapsed() < Duration::from_secs(9));
    port.shutdown().await;
}

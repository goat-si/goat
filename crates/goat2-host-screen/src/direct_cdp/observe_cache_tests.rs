use super::*;
use crate::direct_cdp::ops::dispatch;
use crate::direct_cdp::ops::observe_tests::{runs, scripted};
use crate::direct_cdp::scripts;
use crate::direct_cdp::test_support::*;
use std::sync::atomic::{AtomicU64, Ordering};

async fn observed(fixture: &crate::direct_cdp::ops::observe_tests::Fixture) -> Value {
    let outcome = dispatch(&fixture.handle, "observe", &Map::new(), &[]).await;
    assert_eq!(outcome["kind"], "ok", "{outcome}");
    outcome["value"].clone()
}

fn elements(seen: &Value) -> &[Value] {
    seen["elements"].as_array().unwrap()
}

fn named<'a>(seen: &'a Value, name: &str) -> &'a Value {
    elements(seen)
        .iter()
        .find(|e| e["name"] == name)
        .unwrap_or_else(|| panic!("no {name} in {seen}"))
}

fn has_state(element: &Value, state: &str) -> bool {
    element["states"]
        .as_array()
        .is_some_and(|all| all.iter().any(|s| s == state))
}

#[tokio::test]
async fn observe_noop_cache_short_circuits_and_forces_refresh_on_metrics_focus_url_nonce_or_age() {
    #[derive(Clone)]
    struct MockPageState {
        url: String,
        title: String,
        nonce: String,
        layout_count: u64,
        recalc_style_count: u64,
        focused_id: u64,
        focused_tag: String,
        label: String,
        challenge: Value,
        drift_on_walk: bool,
    }

    let state = Arc::new(Mutex::new(MockPageState {
        url: "https://app.example/dashboard".to_owned(),
        title: "Dashboard".to_owned(),
        nonce: "nonce-1".to_owned(),
        layout_count: 10,
        recalc_style_count: 20,
        focused_id: 1,
        focused_tag: "BUTTON".to_owned(),
        label: "v1".to_owned(),
        challenge: Value::Bool(false),
        drift_on_walk: false,
    }));
    let state_cdp = Arc::clone(&state);
    let observe_runs = Arc::new(AtomicU64::new(0));
    let observe_runs_cdp = Arc::clone(&observe_runs);

    let fixture = scripted("https://app.example/dashboard", move |method, params| {
        let s = state_cdp.lock().unwrap().clone();
        match method {
            "Performance.enable" => Some(Ok(json!({}))),
            "Performance.getMetrics" => Some(Ok(json!({
                "metrics": [
                    {"name": "LayoutCount", "value": s.layout_count},
                    {"name": "RecalcStyleCount", "value": s.recalc_style_count},
                ]
            }))),
            "Runtime.callFunctionOn" if runs(params, scripts::OBSERVE_FN) => {
                observe_runs_cdp.fetch_add(1, Ordering::SeqCst);
                if s.drift_on_walk {
                    let mut guard = state_cdp.lock().unwrap();
                    guard.title = "Drifted Mid-Walk".to_owned();
                    guard.drift_on_walk = false;
                }
                Some(Ok(json!({"result": {"value": {
                    "url": s.url,
                    "title": s.title,
                    "omittedCap": 0,
                    "domGeneration": 1,
                    "frames": [{"frameId": "main", "parentFrameId": null, "url": s.url}],
                    "elements": [{"frameId": "main", "backendNodeId": 1, "role": "button", "name": s.label}],
                }}})))
            }
            "Runtime.callFunctionOn" if runs(params, OBSERVE_NOOP_PROBE_FN) => {
                Some(Ok(json!({"result": {"value": {
                    "nonce": s.nonce,
                    "url": s.url,
                    "title": s.title,
                    "readyState": "complete",
                    "visibilityState": "visible",
                    "scrollX": 0,
                    "scrollY": 0,
                    "innerWidth": 1440,
                    "innerHeight": 900,
                    "domGeneration": 1,
                    "frameCount": 0,
                    "fieldsCapped": false,
                    "fieldsHash": 42,
                    "focused": {
                        "id": s.focused_id,
                        "focusId": s.focused_id,
                        "tag": s.focused_tag,
                        "checked": null,
                        "valueHash": null,
                        "selectionStart": null,
                        "selectionEnd": null,
                        "ariaExpanded": null,
                    }
                }}})))
            }
            "Runtime.callFunctionOn" if runs(params, scripts::CHALLENGE_PROBE_FN) => {
                Some(Ok(json!({"result": {"value": s.challenge}})))
            }
            _ => None,
        }
    })
    .await;
    fixture.handle.with_tab(|t| {
        t.title = "Dashboard".to_owned();
    });

    // 1. First observe builds snapshot; second & third unchanged observes short-circuit.
    let first = observed(&fixture).await;
    assert_eq!(observe_runs.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.transport.sent("DOMSnapshot.captureSnapshot"), 1);
    let second = observed(&fixture).await;
    let third = observed(&fixture).await;
    assert_eq!(first, second);
    assert_eq!(first, third);
    assert_eq!(observe_runs.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.transport.sent("DOMSnapshot.captureSnapshot"), 1);
    assert_eq!(fixture.transport.sent("Performance.enable"), 1);

    // 2. LayoutCount increment forces fresh snapshot.
    {
        let mut s = state.lock().unwrap();
        s.layout_count += 1;
        s.label = "after-layout".to_owned();
    }
    let after_layout = observed(&fixture).await;
    assert_eq!(observe_runs.load(Ordering::SeqCst), 2);
    assert_eq!(elements(&after_layout)[0]["name"], "after-layout");

    // 3. RecalcStyleCount increment forces fresh snapshot.
    {
        let mut s = state.lock().unwrap();
        s.recalc_style_count += 1;
        s.label = "after-style".to_owned();
    }
    let after_style = observed(&fixture).await;
    assert_eq!(observe_runs.load(Ordering::SeqCst), 3);
    assert_eq!(elements(&after_style)[0]["name"], "after-style");

    // 4. Focused-element change forces fresh snapshot.
    {
        let mut s = state.lock().unwrap();
        s.focused_id = 2;
        s.focused_tag = "INPUT".to_owned();
        s.label = "after-focus".to_owned();
    }
    let after_focus = observed(&fixture).await;
    assert_eq!(observe_runs.load(Ordering::SeqCst), 4);
    assert_eq!(elements(&after_focus)[0]["name"], "after-focus");

    // 5. URL change (e.g. pushState) forces fresh snapshot.
    {
        let mut s = state.lock().unwrap();
        s.url = "https://app.example/settings".to_owned();
        s.label = "after-url".to_owned();
    }
    let after_url = observed(&fixture).await;
    assert_eq!(observe_runs.load(Ordering::SeqCst), 5);
    assert_eq!(elements(&after_url)[0]["name"], "after-url");

    // 6. Title change forces fresh snapshot.
    {
        let mut s = state.lock().unwrap();
        s.title = "Settings".to_owned();
        s.label = "after-title".to_owned();
    }
    let after_title = observed(&fixture).await;
    assert_eq!(observe_runs.load(Ordering::SeqCst), 6);
    assert_eq!(elements(&after_title)[0]["name"], "after-title");

    // 7. In-page probe nonce change forces fresh snapshot.
    {
        let mut s = state.lock().unwrap();
        s.nonce = "nonce-2".to_owned();
        s.label = "after-nonce".to_owned();
    }
    let after_nonce = observed(&fixture).await;
    assert_eq!(observe_runs.load(Ordering::SeqCst), 7);
    assert_eq!(elements(&after_nonce)[0]["name"], "after-nonce");

    // 8. Max-age expiry forces fresh snapshot even when metrics and probe stay unchanged.
    backdate_for_test(
        &fixture.handle,
        OBSERVE_CACHE_MAX_AGE + Duration::from_secs(1),
    );
    {
        let mut s = state.lock().unwrap();
        s.label = "after-ttl".to_owned();
    }
    let after_ttl = observed(&fixture).await;
    assert_eq!(observe_runs.load(Ordering::SeqCst), 8);
    assert_eq!(elements(&after_ttl)[0]["name"], "after-ttl");

    // 9. Challenge state flip forces fresh snapshot even if layout/focus/URL/nonce stay unchanged.
    {
        let mut s = state.lock().unwrap();
        s.challenge = json!({"vendor": "turnstile", "kind": "widget"});
        s.label = "after-challenge".to_owned();
    }
    let after_challenge = observed(&fixture).await;
    assert_eq!(observe_runs.load(Ordering::SeqCst), 9);
    assert_eq!(elements(&after_challenge)[0]["name"], "after-challenge");
    assert_eq!(after_challenge["challenge"]["vendor"], "turnstile");

    // 10. Mid-walk drift refuses caching so the next observe rebuilds immediately.
    {
        let mut s = state.lock().unwrap();
        s.challenge = Value::Bool(false);
        s.drift_on_walk = true;
        s.label = "mid-walk-stale".to_owned();
    }
    let _drifted = observed(&fixture).await;
    assert_eq!(observe_runs.load(Ordering::SeqCst), 10);
    let after_drift = observed(&fixture).await;
    assert_eq!(observe_runs.load(Ordering::SeqCst), 11);
    assert_eq!(after_drift["title"], "Drifted Mid-Walk");

    // 11. Different observe filters/query never return a mismatched cached observation.
    let mut query_req = Map::new();
    query_req.insert("query".into(), json!({"role": "link"}));
    let filtered = dispatch(&fixture.handle, "observe", &query_req, &[]).await;
    assert_eq!(filtered["kind"], "ok");
    assert_eq!(observe_runs.load(Ordering::SeqCst), 12);
    assert!(elements(&filtered["value"]).is_empty());
}

#[tokio::test]
async fn observe_noop_cache_detects_in_page_focus_layout_and_url_changes_without_agent_ops() {
    let Some(port) = port_or_skip() else { return };
    let body = concat!(
        r#"<!doctype html><meta charset=utf-8><body style='margin:0'>"#,
        r#"<button id="a">Alpha</button><button id="b">Beta</button><div id="box" style="width:40px;height:20px">box</div>"#,
        r#"<script>"#,
        r#"window.triggerFocus = () => { document.getElementById('b').focus(); };"#,
        r#"window.triggerLayout = () => { document.getElementById('a').textContent = 'Alpha2'; document.getElementById('box').style.width = '180px'; };"#,
        r#"window.triggerUrl = () => { history.pushState({}, '', '/next-route'); };"#,
        // discipline-allow: test-fixed-sleep delayed in-page self-mutation proves cache refresh without agent ops
        r#"window.scheduleSelfMutation = () => { setTimeout(() => { document.getElementById('a').textContent = 'SelfMutated'; }, 40); };"#,
        r#"</script></body>"#
    );
    let server = Server::start(html(body)).await;
    let tab = open(&port, &server.url("/")).await;

    let observe = || async {
        ok_parts(send(&port, json!({"op": "observe", "tabRef": tab})).await)
            .1
            .unwrap()
    };

    let first = observe().await;
    let second = observe().await;
    assert_eq!(first, second);

    // Self-driven in-page mutation (no intervening agent op between first and second observe)
    // must still bust the cache via Performance.getMetrics / probe.
    ok_parts(
        send(
            &port,
            json!({"op": "evaluate", "tabRef": tab, "expression": "window.scheduleSelfMutation(); true"}),
        )
        .await,
    );
    let baseline = observe().await;
    assert!(
        eventually(|| async {
            let cur = observe().await;
            elements(&cur).iter().any(|e| e["name"] == "SelfMutated")
        })
        .await,
        "expected self-driven layout/DOM mutation to refresh from {baseline}"
    );

    // Focus shift must force a fresh snapshot reflecting the newly focused button.
    ok_parts(
        send(
            &port,
            json!({"op": "evaluate", "tabRef": tab, "expression": "window.triggerFocus(); true"}),
        )
        .await,
    );
    let after_focus = observe().await;
    assert!(
        has_state(named(&after_focus, "Beta"), "focused"),
        "{after_focus}"
    );

    // Layout/DOM change must force a fresh snapshot.
    ok_parts(
        send(
            &port,
            json!({"op": "evaluate", "tabRef": tab, "expression": "window.triggerLayout(); true"}),
        )
        .await,
    );
    let after_layout = observe().await;
    assert_eq!(named(&after_layout, "Alpha2")["role"], "button");

    // SPA URL change (pushState) must force a fresh snapshot.
    ok_parts(
        send(
            &port,
            json!({"op": "evaluate", "tabRef": tab, "expression": "window.triggerUrl(); true"}),
        )
        .await,
    );
    let after_url = observe().await;
    assert!(
        after_url["url"]
            .as_str()
            .is_some_and(|u| u.ends_with("/next-route")),
        "{after_url}"
    );
    port.shutdown().await;
}

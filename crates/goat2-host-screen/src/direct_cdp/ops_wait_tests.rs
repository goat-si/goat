use super::*;
use crate::direct_cdp::test_support::*;
use std::sync::Arc;

#[test]
fn globs_match_the_whole_value() {
    assert!(glob_matches("https://*.example/*", "https://a.example/x"));
    assert!(glob_matches("*/done?", "https://x/done1"));
    assert!(!glob_matches("https://*.example/", "https://a.example/x"));
    assert!(glob_matches("*", ""));
}

#[test]
fn conditions_parse_and_evaluate_like_the_helper() {
    assert!(parse_condition(Some(&json!({"loadState": "bogus"}))).is_none());
    assert!(parse_condition(Some(&json!({"text": 3}))).is_none());
    let c = parse_condition(Some(&json!({"urlIncludes": "/done", "loadState": "load"}))).unwrap();
    assert!(evaluate_condition(("https://x/done", "", "loaded"), &c, None, None).met);
    assert!(!evaluate_condition(("https://x/done", "", "loading"), &c, None, None).met);
    let obs = json!({"title": "T", "elements": [
        {"role": "button", "name": "Save", "backendNodeId": 4, "states": ["disabled"]},
    ]});
    let text = parse_condition(Some(&json!({"text": "Save"}))).unwrap();
    assert!(evaluate_condition(("u", "T", "loaded"), &text, Some(&obs), None).met);
    let enabled = parse_condition(Some(&json!({"target": {"kind": "selector", "selector": "role=button[name=\"Save\"]"}, "enabled": true}))).unwrap();
    assert!(!evaluate_condition(("u", "T", "loaded"), &enabled, Some(&obs), None).met);
    let gone = parse_condition(Some(&json!({"target": {"kind": "ref", "elementRef": {"backendNodeId": 9}}, "state": "detached"}))).unwrap();
    assert!(evaluate_condition(("u", "T", "loaded"), &gone, Some(&obs), None).met);
}

#[test]
fn text_is_met_by_what_is_in_view_only() {
    let obs = json!({"title": "Dashboard", "elements": [
        {"role": "text", "text": "Below the fold", "backendNodeId": 1, "states": ["offscreen"]},
        {"role": "button", "name": "Covered", "backendNodeId": 2, "states": ["occluded"]},
        {"role": "text", "text": "In view", "backendNodeId": 3},
    ]});
    let met = |text: &str| {
        let condition = parse_condition(Some(&json!({ "text": text }))).unwrap();
        evaluate_condition(("u", "Dashboard", "loaded"), &condition, Some(&obs), None).met
    };
    assert!(met("In view"));
    for hidden in ["Dashboard", "Below the fold", "Covered"] {
        assert!(!met(hidden), "{hidden}");
    }
}

#[test]
fn a_value_condition_never_tests_a_known_secret() {
    let secrets = vec!["topsecretvalue".to_owned(), "abc".to_owned()];
    assert!(value_is_secret("topsecretvalue", Some(&secrets)));
    assert!(value_is_secret("x-topsecretvalue", Some(&secrets)));
    assert!(value_is_secret("abc", Some(&secrets)));
    assert!(
        value_is_secret("Seoul", None),
        "unreadable secrets hide all"
    );
    // An ordinary value is not blocked for being part of some longer secret.
    assert!(!value_is_secret("secret", Some(&secrets)));
    assert!(!value_is_secret("Seoul", Some(&secrets)));
    assert!(parse_condition(Some(&json!({"value": 3}))).is_none());
}

#[test]
fn needles_overlapping_known_secrets_stay_on_the_masked_path() {
    let secrets = vec!["topsecretvalue".to_owned()];
    assert!(text_overlaps_secret(
        "my topsecretvalue here",
        Some(&secrets)
    ));
    assert!(text_overlaps_secret("secret", Some(&secrets)));
    assert!(!text_overlaps_secret("welcome", Some(&secrets)));
    assert!(text_overlaps_secret("welcome", None));
    assert!(!text_overlaps_secret("   ", None));
}

const PAGE: &str = concat!(
    r#"<html><head><title>Wait</title></head><body><p id="p">loading</p>"#,
    // discipline-allow: test-fixed-sleep the page's own delayed update is the condition wait_for must observe
    r#"<script>setTimeout(() => { document.getElementById('p').textContent = 'ready now'; const b = document.createElement('button'); b.id = 'late'; b.textContent = 'Late'; document.body.appendChild(b); }, 400);</script>"#,
    "</body></html>"
);

#[tokio::test]
async fn waits_and_verifies_against_a_real_page() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_| {
        ("text/html".to_owned(), Vec::new(), PAGE.to_owned())
    }))
    .await;
    let tab = open(&port, &server.url("/page")).await;
    let (_, verified) = ok_parts(
        send(
            &port,
            json!({"op": "verify_state", "tabRef": tab, "condition": {"urlIncludes": "/page"}}),
        )
        .await,
    );
    assert_eq!(verified.unwrap()["met"], true);
    let (_, text) = ok_parts(send(&port, json!({"op": "wait_for", "tabRef": tab, "condition": {"text": "ready now"}, "timeoutMs": 5000})).await);
    let text = text.unwrap();
    assert_eq!(text["status"], "met", "{text}");
    let (_, selector) = ok_parts(send(&port, json!({"op": "wait_for", "tabRef": tab, "condition": {"target": {"kind": "selector", "selector": "#late"}}, "timeoutMs": 5000})).await);
    assert_eq!(selector.unwrap()["status"], "met");
    let (_, timeout) = ok_parts(send(&port, json!({"op": "wait_for", "tabRef": tab, "condition": {"text": "never appears"}, "timeoutMs": 300})).await);
    assert_eq!(timeout.unwrap()["status"], "timeout");
    assert_eq!(
        refusal(send(&port, json!({"op": "wait_for", "tabRef": tab, "condition": {"target": {"kind": "selector", "selector": "[data-token^=\"a\"]"}}})).await),
        "params_not_allowed"
    );
    port.shutdown().await;
}

/// A sandboxed frame of the page's own origin runs in a process of its own, and the tab's session never
/// hears its document finish.
#[tokio::test]
async fn network_idle_is_met_on_a_page_with_a_sandboxed_frame_of_its_own_origin() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|path| {
        let body = match path {
            "/" => r#"<p>outer</p><iframe sandbox="allow-scripts" src="/inner"></iframe>"#,
            _ => "<p>inner</p>",
        };
        ("text/html".to_owned(), Vec::new(), body.to_owned())
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    let idle = json!({"op": "wait_for", "tabRef": tab, "condition": {"loadState": "networkIdle"}, "timeoutMs": 8000});
    assert_eq!(ok_parts(send(&port, idle).await).1.unwrap()["met"], true);
    port.shutdown().await;
}

//! Frames in the observation and as op targets, against a real Chromium: same-origin frames through the
//! page walk, cross-origin ones on their own. `localhost` inside `127.0.0.1` is another site, which most
//! browsers give a process and a session of its own; another port of `127.0.0.1` is another origin of the
//! same site and stays in the page's process.

use super::super::test_support::*;
use super::*;
use crate::direct_cdp::DirectCdpTabPort;
use crate::screen::relay::TabSend;
use goat2_contracts::screen_relay::ScreenTabOutcome;
use goat2_host_secrets::blocked_hosts::{
    BlockedHostCategory, BlockedHostRule, HostMatchScope, all_rules,
};
use std::sync::Arc;

/// One list of packages/secret-redaction: Desktop fences from the same lists and runs the same cases.
fn shared(file: &str, key: &str) -> Vec<String> {
    let mut all: Value = serde_json::from_str(file).unwrap();
    serde_json::from_value(all[key].take()).unwrap()
}

#[test]
fn sign_in_payment_consent_and_captcha_frames_are_fenced() {
    let cases =
        include_str!("../../../../packages/secret-redaction/test/sensitiveSurfaceCases.json");
    for (kind, as_page, as_frame) in [
        ("page", true, true),
        ("frame", false, true),
        ("open", false, false),
    ] {
        for url in shared(cases, kind) {
            assert_eq!(is_sensitive_origin(&url, &[]), as_page, "page {url}");
            assert_eq!(is_fenced_frame_url(&url, &[]), as_frame, "frame {url}");
        }
    }
    assert!(is_fenced_frame_url(
        "https://www.blocked.test/",
        &["blocked.test".to_owned()]
    ));

    let hosts = |wanted: &dyn Fn(&BlockedHostRule) -> bool| -> Vec<&str> {
        let rules = all_rules().filter(|rule| wanted(rule));
        rules.map(|rule| rule.host).collect()
    };
    let listed = |key| shared(goat2_secret_redaction::SENSITIVE_SURFACES_JSON, key);
    let of = |category| hosts(&|rule| rule.category == category);
    assert_eq!(
        listed("paymentHosts"),
        of(BlockedHostCategory::PaymentCheckout)
    );
    assert_eq!(
        listed("identityHosts"),
        of(BlockedHostCategory::IdentityProvider)
    );
    let scoped = hosts(&|rule| rule.scope != HostMatchScope::AllActions);
    assert_eq!(listed("credentialOnlyHosts"), scoped);
}

fn map_of(frames: &[(&str, Option<&str>, &str, bool)]) -> FrameMap {
    let mut map = FrameMap {
        main: "main".into(),
        nodes: HashMap::new(),
        sessions: HashMap::new(),
    };
    for (id, parent, url, own_session) in frames {
        map.nodes.insert(
            (*id).into(),
            FrameNode {
                parent: parent.map(str::to_owned),
                url: (*url).into(),
                loader: format!("L-{id}"),
                origin: String::new(),
                session_root: None,
            },
        );
        if *own_session {
            map.sessions.insert((*id).into(), format!("S-{id}"));
        }
    }
    map
}

#[test]
fn a_frame_is_admitted_only_when_every_frame_above_it_is() {
    let map = map_of(&[
        ("main", None, "https://login.example.com/", false),
        ("ok", Some("main"), "https://widget.test/", true),
        ("blank", Some("main"), "about:blank", false),
        ("in-blank", Some("blank"), "https://widget.test/", true),
        ("pay", Some("main"), "https://js.stripe.com/", true),
        ("in-pay", Some("pay"), "https://widget.test/", true),
        ("orphan", Some("unknown"), "https://widget.test/", true),
        ("d2", Some("ok"), "https://a.test/", true),
        ("d3", Some("d2"), "https://a.test/", true),
        ("d4", Some("d3"), "https://a.test/", true),
        ("d5", Some("d4"), "https://a.test/", true),
        ("d6", Some("d5"), "https://a.test/", true),
    ]);
    let admitted = |frame: &str| map.admit(frame, &[]).is_some();
    assert!(admitted("ok") && admitted("in-blank") && admitted("d5"));
    for frame in ["pay", "in-pay", "orphan", "d6", "missing"] {
        assert!(!admitted(frame), "{frame}");
    }
}

#[test]
fn an_element_id_never_outlives_its_frame_document() {
    let scope = |loader: &str| FrameScope {
        frame_id: "F".into(),
        session_id: "S".into(),
        loader_id: loader.into(),
        card_gateway: false,
    };
    let mut frames = OopifFrames::default();
    let first = frames.slot_for(&scope("one"));
    assert_eq!(frames.slot_for(&scope("one")), first);
    let second = frames.slot_for(&scope("two"));
    assert_ne!(first, second);
    assert!(!frames.slots.contains_key(&first));
    frames.clear();
    assert!(frames.slot_for(&scope("two")) > second);
}

#[test]
fn fenced_frames_inside_a_child_walk_keep_only_their_omission() {
    let frame = |id: &str, parent: Value, url: &str| json!({"frameId": id, "parentFrameId": parent, "url": url, "ownerBackendNodeId": 1});
    let mut raw = json!({
        "frames": [
            frame("F", Value::Null, "https://widget.test/embed"),
            frame("F/1", json!("F"), "https://widget.test/checkout"),
            frame("F/2", json!("F/1"), "https://widget.test/step"),
            frame("F/3", json!("F"), "https://widget.test/step"),
            frame("F/4", json!("F"), "about:srcdoc"),
        ],
        "elements": [
            {"frameId": "F", "backendNodeId": 1, "name": "own"},
            {"frameId": "F/1", "backendNodeId": 2, "name": "Pay now"},
            {"frameId": "F/2", "backendNodeId": 3, "name": "below"},
            {"frameId": "F/3", "backendNodeId": 4, "name": "step"},
            {"frameId": "F/4", "backendNodeId": 5, "name": "inline"},
        ],
    });
    withhold_fenced_subframes(&mut raw, &[]);
    let names: Vec<&str> = raw["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["name"].as_str())
        .collect();
    assert_eq!(names, ["own", "step", "inline"]);
    for index in [1, 2] {
        let entry = &raw["frames"][index];
        assert_eq!(entry["omitted"], "cross_origin");
        assert!(entry.get("url").is_none(), "{entry}");
    }
    assert!(raw["frames"][3]["url"].is_string());
}

const MAIN: &str = r##"<!doctype html><title>main</title><body style="margin:0">
<h1>Main heading</h1>
<iframe id="same" src="/inner" style="position:absolute;left:40px;top:100px;width:400px;height:220px;border:5px solid;padding:3px"></iframe>
<iframe id="widget" src="__CROSS__/widget?cross=__SELF__" style="position:absolute;left:500px;top:100px;width:420px;height:300px;border:4px solid;padding:6px"></iframe>
<iframe id="fenced" src="__CROSS__/login" style="position:absolute;left:40px;top:500px;width:300px;height:200px"></iframe>
<iframe id="far" src="__CROSS__/far" style="position:absolute;left:40px;top:4000px;width:300px;height:200px"></iframe>
<iframe id="stretched" src="/stretched" style="position:absolute;left:40px;top:740px;width:200px;height:100px;border:0;transform:scale(2,1.2);transform-origin:0 0"></iframe>
</body>"##;
const INNER: &str = r##"<!doctype html><body style="margin:0">
<button style="position:absolute;left:10px;top:20px;width:80px;height:30px" onclick="this.textContent='inner clicked'">Inner go</button>
<textarea aria-label="Inner note" oninput="document.getElementById('echo').textContent='lines ' + this.value.split('\n').length" style="position:absolute;left:10px;top:60px"></textarea>
<p id="echo" style="position:absolute;left:10px;top:150px">-</p>
<iframe src="/nested" style="position:absolute;left:200px;top:10px;width:150px;height:100px;border:2px solid"></iframe></body>"##;
const NESTED: &str = r##"<!doctype html><body style="margin:0">
<button style="position:absolute;left:5px;top:5px" onclick="this.textContent='nested clicked'">Nested go</button></body>"##;
const WIDGET: &str = r##"<!doctype html><body style="margin:0">
<button style="position:absolute;left:10px;top:20px;width:80px;height:30px" onclick="this.textContent='widget clicked ' + event.isTrusted">Widget go</button>
<input aria-label="Widget name" style="position:absolute;left:10px;top:60px">
<input aria-label="Widget file" type="file" style="position:absolute;left:10px;top:90px" onchange="document.getElementById('out').textContent='got ' + this.files[0].name">
<input type="password" value="w1dget-pass" style="position:absolute;left:10px;top:120px">
<a href="/login" style="position:absolute;left:10px;top:150px">Widget sign in</a>
<p id="out" style="position:absolute;left:10px;top:180px">no file</p>
<iframe src="/checkout" style="position:absolute;left:10px;top:200px;width:180px;height:60px"></iframe>
<iframe src="/step" style="position:absolute;left:200px;top:200px;width:180px;height:60px;border:0"></iframe>
<iframe src="__CROSS__/deep" style="position:absolute;left:200px;top:20px;width:200px;height:100px;border:0;transform:scale(.5);transform-origin:0 0"></iframe>
<script>console.log('widget ready w1dget-pass')</script></body>"##;
/// Back on the page's own origin, two origins down and at half size.
const DEEP: &str = r##"<!doctype html><body style="margin:0">
<button style="position:absolute;left:20px;top:10px;width:100px;height:40px" onclick="this.textContent='deep clicked'">Deep go</button></body>"##;
const CHECKOUT: &str = r##"<!doctype html><body><button>Pay now</button>
<script>console.log('checkout frame log')</script></body>"##;
/// Turns into a checkout page without loading a new document.
const STEP: &str = r##"<!doctype html><body style="margin:0"><button onclick="this.textContent='step taken'; history.pushState(null, '', '/checkout')">Next step</button></body>"##;
const STRETCHED: &str = r##"<!doctype html><body style="margin:0">
<button style="position:absolute;left:150px;top:70px;width:40px;height:20px;padding:0" onclick="this.textContent='hit'">Edge</button></body>"##;
const LOGIN: &str = r##"<!doctype html><body><button>Fenced button</button>
<script>console.log('fenced frame log')</script></body>"##;
const FAR: &str = r##"<!doctype html><body><button onclick="this.textContent='far clicked'">Far go</button></body>"##;

/// The page's server, and the address of the page with its frames on `cross_host` (None: on another
/// port of the page's own host).
async fn frames_page(cross_host: Option<&str>) -> (Vec<Server>, String) {
    let route: Route = Arc::new(|path| {
        // The addresses a page embeds are handed over in its query.
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let given = |key: &str| {
            url::form_urlencoded::parse(query.as_bytes())
                .find(|(name, _)| name == key)
                .map_or(String::new(), |(_, value)| format!("http://{value}"))
        };
        let body = match path {
            "/inner" => INNER,
            "/nested" => NESTED,
            "/widget" => WIDGET,
            "/login" => LOGIN,
            "/far" => FAR,
            "/checkout" => CHECKOUT,
            "/step" => STEP,
            "/stretched" => STRETCHED,
            "/deep" => DEEP,
            _ => MAIN,
        };
        let body = body
            .replace("__CROSS__", &given("cross"))
            .replace("__SELF__", given("self").trim_start_matches("http://"));
        ("text/html".to_owned(), Vec::new(), body)
    });
    let page = Server::start(route.clone()).await;
    let other = Server::start(route).await;
    let cross = match cross_host {
        Some(host) => format!("{host}:{}", page.port),
        None => format!("127.0.0.1:{}", other.port),
    };
    let address = page.url(&format!("/?cross={cross}&self=127.0.0.1:{}", page.port));
    (vec![page, other], address)
}

async fn observe(port: &DirectCdpTabPort, tab: &Value) -> Value {
    ok_parts(send(port, json!({"op": "observe", "tabRef": tab})).await)
        .1
        .unwrap()
}

fn find<'a>(observed: &'a Value, label: &str) -> Option<&'a Value> {
    observed["elements"].as_array().unwrap().iter().find(|e| {
        [&e["name"], &e["text"]]
            .iter()
            .any(|v| v.as_str().is_some_and(|s| s.contains(label)))
    })
}

fn ref_of(observed: &Value, label: &str) -> Value {
    let element = find(observed, label).unwrap_or_else(|| panic!("no {label} in {observed}"));
    json!({"kind": "ref", "elementRef": {
        "frameId": element["frameId"], "backendNodeId": element["backendNodeId"]
    }})
}

/// Observes until an element with this label shows up (frames load on their own time).
async fn observe_until(port: &DirectCdpTabPort, tab: &Value, label: &str) -> Value {
    observe_when(port, tab, label, |seen| find(seen, label).is_some()).await
}

fn omitted_frames(observed: &Value) -> usize {
    let frames = observed["frames"].as_array().unwrap();
    let omitted = frames.iter().filter(|f| f["omitted"] == "cross_origin");
    omitted.count()
}

async fn observe_when(
    port: &DirectCdpTabPort,
    tab: &Value,
    what: &str,
    ready: impl Fn(&Value) -> bool,
) -> Value {
    let last = tokio::sync::Mutex::new(Value::Null);
    let shown = eventually(|| async {
        let observed = observe(port, tab).await;
        let found = ready(&observed);
        *last.lock().await = observed;
        found
    })
    .await;
    let last = last.into_inner();
    assert!(shown, "{what} never appeared: {last}");
    last
}

async fn act(port: &DirectCdpTabPort, mut request: Value, tab: &Value) -> ScreenTabOutcome {
    request["tabRef"] = tab.clone();
    crate::direct_cdp::ops::on_heap(|| send(port, request)).await
}

#[tokio::test]
async fn frames_are_observed_and_driven_and_sensitive_ones_stay_closed() {
    drive_frames(Some("localhost")).await;
}

/// No browser announces a session for these frames.
#[tokio::test]
async fn cross_origin_frames_in_the_pages_process_work_the_same() {
    drive_frames(None).await;
}

async fn drive_frames(cross_host: Option<&str>) {
    let Some(port) = port_or_skip() else { return };
    let (_servers, address) = frames_page(cross_host).await;
    let tab = open(&port, &address).await;
    // Every frame has loaded: the readable ones show their button, the two fenced ones are omitted.
    let seen = observe_when(&port, &tab, "the whole page", |seen| {
        [
            "Inner go",
            "Nested go",
            "Widget go",
            "Next step",
            "Edge",
            "Deep go",
        ]
        .iter()
        .all(|label| find(seen, label).is_some())
            && omitted_frames(seen) == 2
    })
    .await;

    assert!(
        seen["frameGenerations"]
            .as_object()
            .is_some_and(|frames| frames.len() >= 2)
    );
    // Boxes are in the tab's viewport: frame position + border + padding + the element's own.
    for (label, x, y) in [
        ("Inner go", 40 + 5 + 3 + 10, 100 + 5 + 3 + 20),
        ("Nested go", 48 + 200 + 2 + 5, 108 + 10 + 2 + 5),
        ("Widget go", 500 + 4 + 6 + 10, 100 + 4 + 6 + 20),
        ("Edge", 40 + 2 * 150, 740 + 84),
        ("Deep go", 510 + 200 + 20 / 2, 110 + 20 + 10 / 2),
    ] {
        let bounds = &find(&seen, label).unwrap()["bounds"];
        assert_eq!(
            (bounds["x"].as_f64(), bounds["y"].as_f64()),
            (Some(f64::from(x)), Some(f64::from(y))),
            "{label}"
        );
    }

    // The fenced frame shows only as an omission, its content nowhere; the widget's password neither.
    let whole = seen.to_string();
    assert!(!whole.contains("Fenced button") && !whole.contains("w1dget-pass"));
    assert!(
        !whole.contains("Pay now"),
        "the widget's own checkout: {whole}"
    );
    // In-page waits see admitted cross-origin OOPIF text while keeping fenced frames and passwords closed.
    let (_, waited_admitted) = ok_parts(
        act(
            &port,
            json!({"op": "wait_for", "condition": {"text": "Widget go"}, "timeoutMs": 2000}),
            &tab,
        )
        .await,
    );
    assert_eq!(
        waited_admitted.as_ref().map(|v| &v["met"]),
        Some(&json!(true)),
        "admitted OOPIF text wait: {waited_admitted:?}"
    );
    for blocked_text in ["Fenced button", "w1dget-pass", "Pay now"] {
        let (_, waited_blocked) = ok_parts(
            act(
                &port,
                json!({"op": "wait_for", "condition": {"text": blocked_text}, "timeoutMs": 250}),
                &tab,
            )
            .await,
        );
        assert_eq!(
            waited_blocked.as_ref().map(|v| &v["met"]),
            Some(&json!(false)),
            "blocked OOPIF text wait ({blocked_text}): {waited_blocked:?}"
        );
    }
    let widget_frame = find(&seen, "Widget go").unwrap()["frameId"].clone();
    // No browser id among them: the redaction takes some of those for card numbers.
    for frame in seen["frames"].as_array().unwrap() {
        let id = frame["frameId"].as_str().unwrap();
        let own = id
            .split('/')
            .all(|part| part == "main" || part.starts_with("frame-") || part.starts_with("child-"));
        assert!(own, "{id}");
    }
    assert!(
        seen["frames"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["frameId"] == widget_frame
                && f["url"].as_str().is_some_and(|u| u.contains("/widget")))
    );

    // Clicks land inside each kind of frame.
    for (label, after) in [
        ("Inner go", "inner clicked"),
        ("Nested go", "nested clicked"),
        ("Widget go", "widget clicked true"),
        ("Edge", "hit"),
        ("Deep go", "deep clicked"),
        ("Far go", "far clicked"),
    ] {
        let seen = observe_until(&port, &tab, label).await;
        let clicked = act(
            &port,
            json!({"op": "click", "target": ref_of(&seen, label)}),
            &tab,
        )
        .await;
        ok_parts(clicked);
        observe_until(&port, &tab, after).await;
    }

    // Typing: into a same-origin frame's textarea (a line break stays one), and into the widget.
    let seen = observe_until(&port, &tab, "Widget name").await;
    for (label, text) in [("Inner note", "one\ntwo"), ("Widget name", "Ada")] {
        ok_parts(
            act(
                &port,
                json!({"op": "type_text", "target": ref_of(&seen, label), "text": text}),
                &tab,
            )
            .await,
        );
    }
    let seen = observe_until(&port, &tab, "Widget name").await;
    for label in ["Inner note", "Widget name"] {
        assert_eq!(
            find(&seen, label).unwrap()["field"]["filled"],
            true,
            "{label}"
        );
    }
    assert!(
        find(&seen, "lines 2").is_some(),
        "the line break arrived: {seen}"
    );
    // A role selector finds a frame's element as well.
    ok_parts(
        act(
            &port,
            json!({"op": "set_value", "target": {"kind": "selector", "selector": "role=textbox[name=\"Widget name\"]"}, "text": ""}),
            &tab,
        )
        .await,
    );
    let seen = observe_until(&port, &tab, "Widget name").await;
    assert_eq!(
        find(&seen, "Widget name").unwrap()["field"]["filled"],
        false
    );

    // Upload into the widget.
    let base = tempfile::tempdir().unwrap();
    let file = base.path().join("report.txt");
    std::fs::write(&file, "report").unwrap();
    let request = json!({"op": "upload", "tabRef": tab, "target": ref_of(&seen, "Widget file"), "files": [file]});
    match port
        .send(
            &thread(),
            serde_json::from_value(request).unwrap(),
            soon(),
            &[base.path().to_path_buf()],
        )
        .await
    {
        TabSend::Answered(outcome) => ok_parts(outcome),
        other => panic!("not answered: {other:?}"),
    };
    observe_until(&port, &tab, "got report.txt").await;

    // The widget's console line is in the tab's logs, masked; the fenced frame's is not.
    let (_, logs) = ok_parts(send(&port, json!({"op": "logs", "tabRef": tab})).await);
    let logs = logs.unwrap().to_string();
    assert!(logs.contains("widget ready"), "{logs}");
    assert!(
        ["w1dget-pass", "fenced frame log", "checkout frame log"]
            .iter()
            .all(|hidden| !logs.contains(hidden)),
        "{logs}"
    );

    // A walker id of the main document paired with the child frame's id hits nothing.
    let mixed = json!({"kind": "ref", "elementRef": {"frameId": widget_frame, "backendNodeId": 1}});
    let refused = act(&port, json!({"op": "click", "target": mixed}), &tab).await;
    assert_eq!(refusal(refused), "field_mismatch");

    // A frame that becomes a checkout page without loading one closes with its refs.
    let seen = observe_until(&port, &tab, "Next step").await;
    let step = json!({"op": "click", "target": ref_of(&seen, "Next step")});
    ok_parts(act(&port, step.clone(), &tab).await);
    // The answer to a click can come before the page has run its handler.
    observe_when(&port, &tab, "the closed step frame", |seen| {
        omitted_frames(seen) == 3
            && find(seen, "Next step").is_none()
            && find(seen, "step taken").is_none()
    })
    .await;
    assert_eq!(refusal(act(&port, step, &tab).await), "field_mismatch");

    // The widget moves on to a sign-in page: its elements disappear and old refs are refused.
    let seen = observe_until(&port, &tab, "widget clicked").await;
    let old = ref_of(&seen, "widget clicked");
    ok_parts(
        act(
            &port,
            json!({"op": "click", "target": ref_of(&seen, "Widget sign in")}),
            &tab,
        )
        .await,
    );
    let gone = eventually(|| async {
        let refused = act(&port, json!({"op": "click", "target": old}), &tab).await;
        matches!(refused, ScreenTabOutcome::Refused { .. })
    })
    .await;
    assert!(gone, "an old ref still reached the frame");
    assert!(
        !observe(&port, &tab)
            .await
            .to_string()
            .contains("Fenced button")
    );
    port.shutdown().await;
}

#[tokio::test]
async fn frames_share_one_element_budget() {
    let Some(port) = port_or_skip() else { return };
    let (_servers, address) = frames_page(Some("localhost")).await;
    let tab = open(&port, &address).await;
    observe_until(&port, &tab, "Widget go").await;
    let limited = json!({"op": "observe", "tabRef": tab, "limits": {"elements": 6}});
    let (_, seen) = ok_parts(send(&port, limited).await);
    let seen = seen.unwrap();
    assert_eq!(seen["elements"].as_array().unwrap().len(), 6);
    assert_eq!(seen["truncated"], true);
    port.shutdown().await;
}

#[test]
fn only_listed_gateways_over_https_take_a_card_and_never_one_the_person_blocked() {
    let blocked = ["squareup.com".to_owned()];
    for (url, open) in [
        ("https://js.stripe.com/v3/elements", true),
        ("https://assets.braintreegateway.com/x", true),
        ("http://js.stripe.com/v3", false),
        ("https://js.stripe.com:8443/v3", false),
        ("https://evil-js.stripe.com/", false),
        ("https://js.stripe.com.evil.example/", false),
        ("https://stripe.com/", false),
        ("https://squareup.com/", false),
    ] {
        assert_eq!(gateways::is_card_gateway(url, &blocked), open, "{url}");
    }
    assert!(gateways::is_card_gateway("https://squareup.com/", &[]));
    // Every listed gateway is hidden from agents by its host alone, whatever its address says.
    let listed =
        include_str!("../../../../packages/browser-core/src/page-scripts/card_gateways.json");
    let hosts: Vec<String> = serde_json::from_str(listed).unwrap();
    assert_eq!(hosts.len(), 13);
    for host in hosts {
        assert!(
            is_fenced_frame_url(&format!("https://{host}/x"), &[]),
            "{host}"
        );
    }
}

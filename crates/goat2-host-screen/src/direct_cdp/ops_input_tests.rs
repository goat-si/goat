use super::*;
use crate::direct_cdp::events::handle_transport_event;
use crate::direct_cdp::ops_keys::{key_def, modifier_mask};
use crate::direct_cdp::port::DirectCdpTabPort as Port;
use crate::direct_cdp::security_fetch_webauthn_tests::{insert_tab, make_test_browser};
use crate::direct_cdp::test_support::*;
use crate::direct_cdp::transport::{CdpError, CdpTarget, CdpTransport, TransportEvent};
use goat2_contracts::screen_relay::ScreenTabOutcome;
use std::sync::Arc;

#[test]
fn targets_parse_like_the_helper() {
    let node = |id: u64| json!({"kind": "ref", "elementRef": {"backendNodeId": id}});
    let at = |point: Value| json!({"kind": "point", "point": point});
    let space = |space: &str| at(json!({"x": 400, "y": 300, "coordinateSpace": space}));
    let region = json!({"x": 400, "y": 300, "observationId": "obs-1", "regionId": "reg-1"});
    let shot = || Some(Target::ScreenshotPoint(400.0, 300.0));
    let empty = json!({"kind": "selector", "selector": ""});
    for (raw, target) in [
        (node(7), Some(Target::Ref(7))),
        (node(0), None),
        (at(json!({"x": 1.5, "y": 2})), Some(Target::Point(1.5, 2.0))),
        (empty, None),
        (json!({"kind": "nope"}), None),
        (space("screenshot"), shot()),
        (at(region), shot()),
        (space("css"), Some(Target::Point(400.0, 300.0))),
    ] {
        assert_eq!(parse_target(Some(&raw)), target, "{raw}");
    }
    let role = |role: &str, name: Option<&str>| Some((role.to_owned(), name.map(str::to_owned)));
    let quoted = parse_role_selector(r#"role=button[name="Go \"now\""]"#);
    assert_eq!(quoted, role("button", Some("Go \"now\"")));
    assert_eq!(parse_role_selector("role=Link"), role("link", None));
    assert_eq!(parse_role_selector("button.primary"), None);
    assert_eq!(parse_role_selector("role=a b"), None);

    // B5 unified role selector: substring default, exact (`s`/`exact`), RegExp, and NFC normalization.
    let nfd_korean: String = "한글 저장".nfd().collect();
    let korean = json!(nfd_korean).to_string();
    for (name, candidate, matches) in [
        (r#""submit order""#, "Submit Order #42", true),
        (r#""Submit Order" s"#, "Submit Order #42", false),
        (r#""Submit Order" s"#, "Submit   Order", true),
        (r"/order #\d+$/i", "Submit Order #42", true),
        (r"/order #\d+$/i", "Cancel", false),
        (&korean, "한글 저장", true),
    ] {
        let spec = parse_role_selector_spec(&format!("role=button[name={name}]"));
        let (role, matcher) = spec.unwrap();
        assert_eq!(role, "button");
        let matcher = matcher.unwrap();
        let compiled = match &matcher {
            RoleNameMatcher::Regex { source, flags } => compile_role_regex(source, flags),
            _ => None,
        };
        let got = matches_role_name(&matcher, compiled.as_ref(), candidate);
        assert_eq!(got, matches, "{name} {candidate}");
    }

    // ops_wait::evaluate_condition supports RegExp role selectors too.
    let order = Target::Selector(r#"role=button[name=/order #\d+$/i]"#.into());
    let cond = crate::direct_cdp::ops_wait::Condition {
        target: Some(order),
        ..Default::default()
    };
    let button = json!({"backendNodeId": 5, "role": "button", "name": "Submit Order #42"});
    let obs = json!({"title": "Shop", "elements": [button]});
    let checked = crate::direct_cdp::ops_wait::evaluate_condition(
        ("https://a.example/", "Shop", "loaded"),
        &cond,
        Some(&obs),
        None,
    );
    assert!(checked.met);
}

#[test]
fn keys_and_modifiers_map_to_cdp() {
    let enter = key_def("Enter").unwrap();
    let sends = (enter.code.as_str(), enter.key_code, enter.text.as_deref());
    assert_eq!(sends, ("Enter", 13, Some("\r")));
    let a = key_def("a").unwrap();
    assert_eq!((a.code.as_str(), a.key_code), ("KeyA", 65));
    assert_eq!(key_def("F5").unwrap().key_code, 116);
    assert_eq!(key_def("?").unwrap().code, "Slash");
    assert!(key_def("NotAKey").is_none());
    assert!(key_def("F13").is_none());
    assert_eq!(modifier_mask(&["ctrl".to_owned(), "shift".to_owned()]), 10);
    let both = parse_modifiers(Some(&json!(["alt", "meta"])));
    assert_eq!(both.unwrap(), ["alt", "meta"]);
    assert_eq!(parse_modifiers(Some(&json!(["hyper"]))), None);
}

const PAGE: &str = r#"<html><style>body > * { position: absolute; left: 10px }</style><body style="margin:0">
<button id="b" style="top:10px;width:120px;height:40px" onclick="out.textContent='clicked'+event.detail">Press me</button>
<p id="out" style="top:60px">none</p>
<input id="name" aria-label="Name" style="top:100px" oninput="mirror.textContent='typed:'+this.value">
<p id="mirror" style="top:130px">-</p>
<select id="pick" aria-label="Pick" style="top:170px" onchange="picked.textContent='picked:'+this.value">
  <option value="a">Alpha</option><option value="b">Beta</option></select>
<p id="picked" style="top:200px">-</p><p id="pressed" style="top:240px">-</p>
<div id="pad" style="left:300px;top:10px;width:200px;height:200px;background:#eee"></div>
<p id="drag" style="left:300px;top:220px">-</p><div style="top:0;height:4000px;width:1px"></div><script>
let moves = 0, down = false;
onkeydown = (e) => { pressed.textContent = 'key:' + e.key + (e.ctrlKey ? '+ctrl' : ''); };
pad.onmousedown = () => { down = true; moves = 0; };
onmousemove = () => { if (down) moves++; };
onmouseup = () => { if (down) { down = false; drag.textContent = 'dragged:' + moves; } };
onscroll = () => { pressed.textContent = 'scrolled:' + Math.round(scrollY); };
</script></body></html>"#;

async fn page_text(port: &Port, tab: &Value) -> String {
    let (_, page) = ok_parts(send(port, json!({"op": "read_page", "tabRef": tab})).await);
    page.unwrap().to_string()
}

pub(super) async fn open_page(port: &Port, body: &'static str) -> (Server, Value) {
    let server = Server::start(html(body)).await;
    let tab = open(port, &server.url("/")).await;
    (server, tab)
}

async fn assert_refusal(port: &Port, tab: &Value, op: Value, expected: &str) {
    let outcome = run_op(port, tab, op.clone()).await;
    assert_eq!(refusal(outcome), expected, "{op}");
}

pub(super) fn selector(s: &str) -> Value {
    json!({"kind": "selector", "selector": s})
}

#[tokio::test]
async fn input_ops_drive_a_real_page() {
    let Some(port) = port_or_skip() else { return };
    let (_server, tab) = open_page(&port, PAGE).await;
    let double = json!({"op": "click", "tabRef": tab, "target": selector("#b"), "count": 2});
    let clicked = send(&port, double).await;
    assert!(
        matches!(&clicked, ScreenTabOutcome::Ok { receipt, .. } if receipt.is_some()),
        "{clicked:?}"
    );
    assert!(page_text(&port, &tab).await.contains("clicked2"));
    let field = |op: &str, id: &str, key: &str, value: Value| json!({"op": op, "target": selector(id), (key): value});
    let chord = json!({"op": "press_key", "key": "k", "modifiers": ["ctrl"]});
    let drag = json!({"op": "drag", "steps": 5,
        "from": {"kind": "point", "point": {"x": 320, "y": 30}},
        "to": {"kind": "point", "point": {"x": 480, "y": 180}}});
    let typed = field("type_text", "#name", "text", json!("hello"));
    let set = field("set_value", "#name", "text", json!("replaced"));
    let picked = field("select", "#pick", "label", json!("Beta"));
    for (op, shows) in [
        // A role selector resolves through the observation.
        (click_on(r#"role=button[name="Press me"]"#), "clicked1"),
        (typed, "typed:hello"),
        (set, "typed:replaced"),
        (picked, "picked:b"),
        (chord, "key:k+ctrl"),
        (drag, "dragged:5"),
    ] {
        ok_parts(run_op(&port, &tab, op).await);
        assert!(page_text(&port, &tab).await.contains(shows), "{shows}");
    }
    ok_parts(run_op(&port, &tab, json!({"op": "scroll", "deltaY": 600})).await);
    assert!(read_until(&port, &tab, "scrolled:").await);

    // Refusals happen before any effect.
    let quadruple = field("click", "#b", "count", json!(4));
    let unknown_key = json!({"op": "press_key", "key": "NotAKey"});
    let no_choice = json!({"op": "select", "target": selector("#pick")});
    assert_refusal(&port, &tab, click_on("#missing"), "field_mismatch").await;
    for op in [quadruple, unknown_key, no_choice] {
        assert_refusal(&port, &tab, op, "params_not_allowed").await;
    }
    port.shutdown().await;
}

const B6_PAGE: &str = r#"<html><style>body > * { position: absolute; left: 10px }</style><body style="margin:0">
<div id="rich" contenteditable="true" aria-label="Rich Editor" style="top:10px;width:260px;height:80px">old</div>
<p id="written" style="top:100px">-</p>
<button id="upload-trigger" style="top:140px;width:140px;height:36px" onclick="picker.click()">Upload via Button</button>
<input id="picker" type="file" style="display:none"><p id="uploaded" style="top:185px">files:none</p>
<canvas id="board" width="200" height="100" style="left:320px;top:10px;width:200px;height:100px;background:#eef"></canvas>
<p id="drawn" style="left:320px;top:120px">canvas:none</p>
<div id="lit" style="left:320px;top:160px;width:260px;height:80px">
  Bare Slotted Text
  <span>Slotted Light Text</span>
</div>
<div id="sealed" style="left:320px;top:250px;width:120px;height:36px"></div><script>
const pressed = [];
const show = () => { written.textContent = 'keys:' + pressed.join(',') + '|text:' + JSON.stringify(rich.innerText); };
rich.onkeydown = (e) => {
  if (e.key === 'Enter' || e.key === 'Tab') pressed.push(e.key);
  if (e.key === 'Tab') { e.preventDefault(); document.execCommand('insertText', false, '\t'); }
  show();
};
rich.oninput = show;
picker.onchange = () => { uploaded.textContent = 'files:' + Array.from(picker.files, (f) => f.name).join(','); };
board.onclick = (e) => { drawn.textContent = 'canvas:' + Math.round(e.clientX) + ',' + Math.round(e.clientY); };
// Nested open shadow DOM with <slot> + fallback slot (Lit pattern)
const outer = lit.attachShadow({ mode: 'open' });
outer.innerHTML = '<div><slot></slot></div><slot name="empty">Fallback Slot Text</slot><slot hidden>Hidden Slot Text</slot>';
outer.firstChild.attachShadow({ mode: 'open' }).innerHTML = '<h3>Nested Shadow Heading</h3><slot></slot>';
// Closed shadow non-editable button (verifies set_value refuses without clicking)
sealed.attachShadow({ mode: 'closed' }).innerHTML =
  '<button aria-label="Closed Only Btn" style="width:100px;height:32px">Closed Only Btn</button>';
</script></body></html>"#;

#[tokio::test]
async fn b6_rich_editor_file_chooser_canvas_dpr_and_lit_shadow_dom() {
    let Some(port) = port_or_skip() else { return };
    let (_server, tab) = open_page(&port, B6_PAGE).await;

    let ok = async |op: Value| value_of(&port, &tab, op).await;

    // 1. Lit nested Shadow DOM + <slot> + fallback + <canvas> role in observe() and read_page().
    let obs = ok(json!({"op": "observe"})).await;
    let find = |key: &str, wanted: &str| {
        let mut all = obs["elements"].as_array().unwrap().iter();
        let found = all.find(|e| e[key] == wanted);
        found.unwrap_or_else(|| panic!("no {key} {wanted}: {obs}"))
    };
    let at =
        |e: &Value| json!({"kind": "ref", "elementRef": {"backendNodeId": e["backendNodeId"]}});
    find("role", "canvas");
    let read = page_text(&port, &tab).await;
    for shown in [
        "Nested Shadow Heading",
        "Slotted Light Text",
        "Bare Slotted Text",
        "Fallback Slot Text",
    ] {
        assert!(read.contains(shown), "{shown}: {read}");
    }
    assert!(!read.contains("Hidden Slot Text"), "{read}");

    // Bare slotted text node has bounds and clicking it does not crash center_by_id.js or latch unknown_effect.
    let slotted = find("text", "Bare Slotted Text");
    assert!(slotted.get("bounds").is_some(), "{slotted}");
    ok(json!({"op": "click", "target": at(slotted)})).await;

    // Closed-shadow non-editable button refuses set_value with field_mismatch without mutating.
    let nope =
        json!({"op": "set_value", "target": at(find("name", "Closed Only Btn")), "text": "nope"});
    assert_eq!(refusal(run_op(&port, &tab, nope).await), "field_mismatch");

    // 2. ContentEditable rich editor: set_value clears "old" and replaces via real Enter/Tab + NFC Korean.
    let rich_text = format!("alpha\n\t{}", "한글".nfd().collect::<String>());
    ok(json!({"op": "set_value", "target": selector("#rich"), "text": rich_text})).await;
    let after_rich = page_text(&port, &tab).await;
    assert!(after_rich.contains("keys:Enter,Tab"), "{after_rich}");
    assert!(after_rich.contains("한글"), "{after_rich}");
    assert!(!after_rich.contains("old"), "{after_rich}");

    // 3. Page.fileChooserOpened deterministic button upload + post-click single-file mismatch settles as unknown/lost_channel.
    let tmp = tempfile::tempdir().unwrap();
    let [f1, f2] = ["report.txt", "extra.txt"].map(|name| tmp.path().join(name));
    std::fs::write(&f1, b"hello").unwrap();
    std::fs::write(&f2, b"world").unwrap();
    let roots = vec![tmp.path().to_path_buf()];

    let upload = async |files: Value| {
        match port
        .send(
            &thread(),
            request(json!({"op": "upload", "tabRef": tab, "target": selector("#upload-trigger"), "files": files})),
            soon(),
            &roots,
        )
        .await
    {
        crate::screen::relay::TabSend::Answered(o) => o,
        other => panic!("not answered: {other:?}"),
    }
    };
    let multi_after_click = upload(json!([f1.to_string_lossy(), f2.to_string_lossy()])).await;
    assert!(
        matches!(multi_after_click, ScreenTabOutcome::Unknown { .. }),
        "post-click multi-file mismatch must settle unknown, got {multi_after_click:?}"
    );
    ok(json!({"op": "observe"})).await;
    ok_parts(upload(json!([f1.to_string_lossy()])).await);
    assert!(read_until(&port, &tab, "files:report.txt").await);

    // 5. Screenshot returns DPR/scale metadata (scale = pixelWidth / cssWidth) and screenshot-space click maps onto canvas.
    let shot = ok(json!({"op": "screenshot"})).await;
    let size = |key: &str| shot[key].as_f64().unwrap_or(0.0);
    for key in ["pixelWidth", "cssWidth", "dpr", "pageScaleFactor"] {
        assert!(size(key) > 0.0, "{key}: {shot}");
    }
    let scale = size("scale");
    let ratio = size("pixelWidth") / size("cssWidth");
    assert!((scale - ratio).abs() < 0.01, "{shot}");
    // Canvas sits at CSS (320..520, 10..110); click CSS (420, 60) via screenshot pixels (420 * scale, 60 * scale).
    let pixel = |css: f64| (css * scale).round() as i32;
    let point = json!({"x": pixel(420.0), "y": pixel(60.0), "coordinateSpace": "screenshot"});
    ok(json!({"op": "click", "target": {"kind": "point", "point": point}})).await;
    assert!(page_text(&port, &tab).await.contains("canvas:420,60"));

    port.shutdown().await;
}

#[tokio::test]
async fn b7_direct_cdp_observe_filters_read_page_options_click_checked_timeout_and_dialog_seq() {
    let Some(port) = port_or_skip() else { return };
    let html = r#"<!doctype html><title>B7</title><body style="margin:0">
      <p>Outside paragraph</p><button>OutBtn</button>
      <div id="panel"><h2>Panel Heading</h2><p>Panel paragraph text alpha beta gamma.</p>
        <a href="https://example.org/docs">Docs Link</a><button id="btn-in">InBtn</button><input id="chk" type="checkbox">
        <input id="chk-dis" type="checkbox" disabled><button id="btn-dialog" onclick="ask()">TriggerDialog</button></div>
      <div style="height:2400px"></div><button>FarBelow</button><div id="log"></div><script>
        let clicks = 0;
        chk.onclick = () => { clicks += 1; log.textContent = 'chk:' + chk.checked + ':clicks:' + clicks; };
        // discipline-allow: test-fixed-sleep open modal dialog asynchronously after click handler returns
        const ask = () => setTimeout(() => { log.textContent = 'dlg:' + confirm('Step 1?') + ':' + prompt('Step 2?', 'def'); }, 10);
        // discipline-allow: test-fixed-sleep intentionally delay element mount to verify click timeoutMs polling
        setTimeout(() => { panel.insertAdjacentHTML('beforeend',
          '<button id="btn-delayed" onclick="log.textContent = \'delayed:clicked\'">LateBtn</button>'); }, 250);
      </script></body>"#;
    let (_server, tab) = open_page(&port, html).await;

    let ok = async |op: Value| value_of(&port, &tab, op).await;
    let refuses = async |op: Value| {
        assert_eq!(refusal(run_op(&port, &tab, op).await), "field_mismatch");
    };

    // 1. observe({ interactiveOnly, fullPage: false, scope }) + unmatched scope refusal.
    let has = |seen: &Value, key: &str, wanted: &str| {
        let elements = seen["elements"].as_array().unwrap();
        elements.iter().any(|e| e[key] == wanted)
    };
    let interactive = ok(json!({"op": "observe", "interactiveOnly": true})).await;
    assert!(has(&interactive, "name", "InBtn"), "{interactive}");
    for role in ["text", "heading"] {
        assert!(!has(&interactive, "role", role), "{role}: {interactive}");
    }
    let in_view = ok(json!({"op": "observe", "fullPage": false})).await;
    assert!(!has(&in_view, "name", "FarBelow"), "{in_view}");
    let scoped = ok(json!({"op": "observe", "scope": "#panel"})).await;
    assert!(has(&scoped, "name", "InBtn"), "{scoped}");
    assert!(!has(&scoped, "name", "OutBtn"), "{scoped}");
    refuses(json!({"op": "observe", "scope": "#no-such-panel"})).await;

    // 2. read_page({ format: "markdown" | "text", offset, maxChars, scope }) + invalid format refusal.
    let read = json!({"op": "read_page", "format": "markdown", "scope": "#panel"});
    let markdown = ok(read).await["text"].as_str().unwrap().to_owned();
    assert!(markdown.contains("## Panel Heading"), "{markdown}");
    let link = "[Docs Link](https://example.org/docs)";
    assert!(markdown.contains(link), "{markdown}");
    assert!(!markdown.contains("Outside paragraph"), "{markdown}");
    let first =
        ok(json!({"op": "read_page", "format": "text", "scope": "#panel", "maxChars": 20})).await;
    let told = [&first["format"], &first["hasMore"], &first["nextOffset"]];
    assert_eq!(told, [&json!("text"), &json!(true), &json!(20)]);
    assert!(!first["text"].as_str().unwrap().contains("## "));
    let second = ok(json!({"op": "read_page", "format": "text", "scope": "#panel", "offset": 20, "maxChars": 30})).await;
    assert_eq!(second["offset"], 20);
    assert!(!second["text"].as_str().unwrap().is_empty());
    let html = json!({"op": "read_page", "tabRef": tab, "format": "html"});
    assert!(
        serde_json::from_value::<goat2_contracts::screen_relay::ScreenTabRequest>(html).is_err(),
        "wire contract must reject unsupported read_page format"
    );

    // 3. click({ timeoutMs }) waits for delayed button and clicks it.
    ok(json!({"op": "click", "target": selector("#btn-delayed"), "timeoutMs": 3000})).await;
    assert!(page_text(&port, &tab).await.contains("delayed:clicked"));

    // 4. click({ checked }) toggles when different, skips when already matching, refuses non-checkable / disabled.
    let check = |id: &str| json!({"op": "click", "target": selector(id), "checked": true});
    for _ in 0..2 {
        ok(check("#chk")).await;
        assert!(page_text(&port, &tab).await.contains("chk:true:clicks:1"));
    }
    refuses(check("#btn-in")).await;
    refuses(check("#chk-dis")).await;

    // 5. Monotonic dialog.seq across chained confirm -> prompt.
    ok(click_on("#btn-dialog")).await;
    let mut last = 0u64;
    for kind in ["confirm", "prompt"] {
        let mut seq = 0u64;
        for _ in 0..40 {
            let dialog = ok(json!({"op": "observe"})).await["dialog"].clone();
            if dialog["type"] == kind {
                seq = dialog["seq"].as_u64().unwrap_or(0);
                break;
            }
            // discipline-allow: test-fixed-sleep bounded poll interval awaiting modal dialog event
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(seq > last, "{kind} dialog seq: {seq} > {last}");
        last = seq;
        ok(json!({"op": "dialog", "accept": true, "promptText": "ok"})).await;
    }
    assert!(page_text(&port, &tab).await.contains("dlg:true:ok"));

    port.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn target_retries_pause_on_the_ladder_and_never_past_the_end() {
    let mut retry = crate::direct_cdp::ops::ActionabilityRetry::default();
    let end = Instant::now() + std::time::Duration::from_millis(1_500);
    let mut pauses = Vec::new();
    for _ in 0..7 {
        let from = Instant::now();
        retry.pause(end).await;
        pauses.push(from.elapsed().as_millis());
    }
    assert_eq!(pauses, [20, 100, 100, 500, 500, 280, 0]);
}

// Browser wave 3: actionability, drag and drop, form and shadow parity.

/// Serves "/" with every __CROSS__ replaced by the address of another origin, and /frame on both.
async fn framed(
    cross_host: Option<&str>,
    main: &'static str,
    frame: &'static str,
) -> (Vec<Server>, String) {
    let route: Route = Arc::new(move |path: &str| {
        let cross = path.split_once("cross=").map_or("", |(_, c)| c).to_owned();
        let body = if path.starts_with("/frame") {
            frame
        } else {
            main
        };
        (
            "text/html".to_owned(),
            Vec::new(),
            body.replace("__CROSS__", &format!("http://{cross}")),
        )
    });
    let page = Server::start(route.clone()).await;
    let other = Server::start(route).await;
    let cross = match cross_host {
        Some(host) => format!("{host}:{}", page.port),
        None => format!("127.0.0.1:{}", other.port),
    };
    let address = page.url(&format!("/?cross={cross}"));
    (vec![page, other], address)
}

pub(super) async fn run_op(port: &Port, tab: &Value, mut op: Value) -> ScreenTabOutcome {
    op["tabRef"] = tab.clone();
    send(port, op).await
}

async fn value_of(port: &Port, tab: &Value, op: Value) -> Value {
    let (_, value) = ok_parts(run_op(port, tab, op).await);
    value.unwrap_or_default()
}

/// The first observed element whose name or text holds the label, as a ref target.
async fn ref_to(port: &Port, tab: &Value, label: &str) -> Value {
    let found = tokio::sync::Mutex::new(Value::Null);
    let shown = eventually(|| async {
        let seen = value_of(port, tab, json!({"op": "observe"})).await;
        let element = seen["elements"].as_array().unwrap().iter().find(|e| {
            [&e["name"], &e["text"]]
                .iter()
                .any(|v| v.as_str().is_some_and(|s| s.contains(label)))
        });
        let Some(element) = element else { return false };
        *found.lock().await = json!({"kind": "ref", "elementRef": {
            "frameId": element["frameId"], "backendNodeId": element["backendNodeId"]}});
        true
    })
    .await;
    assert!(shown, "{label} never appeared");
    found.into_inner()
}

const LAYERS: &str = r#"<!doctype html><body style="margin:0;height:4000px">
<button id="plain" style="position:absolute;left:20px;top:300px" onclick="log.textContent+=' plain'">Plain</button>
<button id="covered" style="position:absolute;left:300px;top:300px;width:100px;height:40px" onclick="log.textContent+=' covered'">Covered</button>
<div id="cover" style="position:absolute;left:280px;top:280px;width:200px;height:100px;background:#ccc" onclick="log.textContent+=' cover'"></div>
<div style="position:absolute;left:20px;top:420px;width:120px;height:40px;overflow:clip"><button id="clipped" style="position:absolute;left:400px;top:0" onclick="log.textContent+=' clipped'">Clipped</button></div>
<button id="under-bar" style="position:absolute;left:20px;top:700px" onclick="log.textContent+=' bar'">Under the bar</button>
<div id="bar" style="position:fixed;left:0;right:0;top:0;height:60px;background:#eee"></div>
<div id="host" style="position:absolute;left:800px;top:300px"></div><div id="shut" style="position:absolute;left:800px;top:400px"></div>
<a id="flat" style="position:absolute;left:600px;top:450px;width:100px;height:0"></a><div style="position:absolute;left:590px;top:420px;width:150px;height:60px;background:#ccc" onclick="log.textContent+=' flat'"></div>
<p id="log" style="position:absolute;left:20px;top:500px">log:</p>
<script>
const root = document.getElementById('host').attachShadow({mode: 'open'});
root.innerHTML = '<div style="position:relative;width:300px;height:60px"><button id="free" style="position:absolute;left:0;top:0;width:80px;height:30px">Shadow free</button><button id="hid" style="position:absolute;left:120px;top:0;width:80px;height:30px">Shadow hid</button><i style="position:absolute;left:110px;top:0;width:120px;height:50px;background:#aaa"></i></div>';
root.getElementById('free').onclick = () => log.textContent += ' free';
root.getElementById('hid').onclick = () => log.textContent += ' hid';
const shut = document.getElementById('shut').attachShadow({mode: 'closed'});
shut.innerHTML = '<style>button{position:absolute;left:0;width:120px;height:40px}</style><button id="in">Shut inside</button><i style="position:absolute;width:160px;height:80px;background:#ccc"></i>'
 + '<button id="near" style="top:120px">Shut free</button><button id="far" style="top:1600px">Shut far</button>';
for (const id of ['in', 'near', 'far']) shut.getElementById(id).onclick = () => log.textContent += ' ' + id;
</script></body>"#;

fn click_on(id: &str) -> Value {
    json!({"op": "click", "target": selector(id)})
}

/// A click whose target is covered is refused before anything reaches the page, not even a scroll; one that is
/// clipped away wherever it scrolls is refused after the scroll. Neither sends a mouse event. A target without an area,
/// such as an anchor around floating content, gives the hit test nothing to judge: its click goes out.
#[tokio::test]
async fn a_covered_or_clipped_target_is_refused_and_never_clicked() {
    let Some(port) = port_or_skip() else { return };
    let (_server, tab) = open_page(&port, LAYERS).await;
    ok_parts(run_op(&port, &tab, click_on("#plain")).await);
    assert!(read_until(&port, &tab, "log: plain").await);
    assert_refusal(&port, &tab, click_on("#covered"), "occluded").await;
    let clipped = click_on("#clipped");
    assert_refusal(&port, &tab, clipped, "scrolled_not_in_viewport").await;
    ok_parts(run_op(&port, &tab, click_on("#flat")).await);
    // The hit test walks into shadow roots, open and closed: a free button there takes the click, a covered one does not.
    for (label, expected) in [
        ("Shadow free", "ok"),
        ("Shadow hid", "occluded"),
        ("Shut inside", "occluded"),
        ("Shut free", "ok"),
        ("Shut far", "ok"),
    ] {
        let target = ref_to(&port, &tab, label).await;
        let click = json!({"op": "click", "target": target});
        assert_outcomes(&port, &tab, [(click, expected)]).await;
    }
    // Whatever was refused would have logged its own name in between.
    assert!(read_until(&port, &tab, "log: plain flat free near far").await);
    port.shutdown().await;
}

/// A bar pinned to an edge of the viewport only covers what is scrolled under it, so the target is scrolled to the
/// middle and clicked. A layer over the whole viewport still covers it there.
#[tokio::test]
async fn a_target_under_a_pinned_bar_is_scrolled_out_and_one_under_a_modal_is_not() {
    let Some(port) = port_or_skip() else { return };
    let (_server, tab) = open_page(&port, LAYERS).await;
    let script = |expression: &str| json!({"op": "evaluate", "expression": expression});
    ok_parts(run_op(&port, &tab, script("window.scrollTo(0, 690)")).await);
    ok_parts(run_op(&port, &tab, click_on("#under-bar")).await);
    assert!(read_until(&port, &tab, "log: bar").await);
    let modal = "window.scrollTo(0, 2500); document.getElementById('bar').style.height = '100%'";
    ok_parts(run_op(&port, &tab, script(modal)).await);
    assert_refusal(&port, &tab, click_on("#under-bar"), "scrolled_occluded").await;
    port.shutdown().await;
}

/// A label passes a left click on to its field, and a code editor to its own textarea. Neither does for a right click.
#[tokio::test]
async fn a_left_click_passes_through_a_label_or_an_editor_and_a_right_one_does_not() {
    let Some(port) = port_or_skip() else { return };
    let (_server, tab) = open_page(
        &port,
        r#"<body style="margin:0"><label style="position:relative;display:block;width:200px;height:40px">
        <input type="checkbox" id="box" style="position:absolute;left:10px;top:10px;margin:0" onchange="out.textContent='box:'+this.checked">
        <span style="position:absolute;inset:0;background:#ccc">Art</span></label><div style="position:relative;width:200px;height:40px"><input type="radio" id="ring" onchange="out.textContent='ring:'+this.checked">
        <label for="ring" style="position:absolute;inset:0;background:#ccc">Ring</label></div><div style="position:relative"><input id="name" onfocus="out.textContent='in name'">
        <label for="name" style="position:absolute;inset:0;background:#ccc">Name</label></div><div class="ace_editor" style="position:relative;height:60px"><textarea id="keys"
        onfocus="out.textContent='in keys'" style="position:absolute;z-index:-1"></textarea><div style="height:60px" onmousedown="event.preventDefault(); keys.focus()">code</div></div><p id="out">-</p>"#,
    ).await;
    for (id, shows) in [
        ("#box", "box:true"),
        ("#name", "in name"),
        ("#keys", "in keys"),
    ] {
        let right = json!({"op": "click", "target": selector(id), "button": "right"});
        assert_eq!(refusal(run_op(&port, &tab, right).await), "occluded");
        ok_parts(run_op(&port, &tab, click_on(id)).await);
        assert!(read_until(&port, &tab, shows).await, "{id}");
    }
    for (id, want) in [("#box", false), ("#ring", true)] {
        let click = json!({"op": "click", "target": selector(id), "checked": want});
        ok_parts(run_op(&port, &tab, click).await);
        let wait =
            json!({"op": "wait_for", "condition": {"target": selector(id), "checked": want}});
        let (_, value) = ok_parts(run_op(&port, &tab, wait).await);
        assert_eq!(value.unwrap()["met"], true, "{id}");
    }
    port.shutdown().await;
}

/// Runs each op and compares its outcome: ok, "differs" when the field holds something else, or the reason.
pub(super) async fn assert_outcomes(
    port: &Port,
    tab: &Value,
    cases: impl IntoIterator<Item = (Value, &'static str)>,
) {
    let mut wrong = Vec::new();
    for (op, expected) in cases {
        let outcome = serde_json::to_value(run_op(port, tab, op.clone()).await).unwrap();
        let differs = outcome["value"]["matches"] == json!(false);
        let said = outcome["reason"].as_str().or(outcome["kind"].as_str());
        if said.filter(|_| !differs).unwrap_or("differs") != expected {
            wrong.push(format!("{op}: {outcome}, not {expected}"));
        }
        // An unknown outcome holds the tab until it is observed.
        let (_, seen) = ok_parts(run_op(port, tab, json!({"op": "observe"})).await);
        if seen.is_some_and(|seen| !seen["dialog"].is_null()) {
            assert_refusal(port, tab, click_on("body"), "dialog_open").await;
            ok_parts(run_op(port, tab, json!({"op": "dialog", "accept": true})).await);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const LISTS: &str = r#"<!doctype html><p id="out">log:</p>
<select id="off" disabled><option>a</option></select>
<select id="many" multiple><option>x</option><option disabled>y</option><optgroup disabled label="G"><option>g</option></optgroup><option>z</option></select>
<select id="one"><option value="">Pick</option><option value="us">United States</option><option value="kr">&#54620;&#44397;</option><option value="s1">Same</option>
<option value="s2">Same</option><option value="us">United States</option><option hidden>shy</option><option style="display:none">none</option></select>
<select id="gone" style="display:none"><option>a</option><option>b</option></select><select id="veiled" style="visibility:hidden"><option>a</option><option>b</option></select>
<select id="anew" onchange="const next = this.cloneNode(true); next.value = this.value; this.replaceWith(next)"><option>a</option><option>b</option></select>
<select id="reused" onchange="this.options[1].value = 'c'"><option>a</option><option>b</option></select><select id="speaks" onchange="for (const o of this.options) o.label = o.value + '!'"><option>a</option><option>b</option></select>
<select id="back" onchange="this.value = 'a'"><option>a</option><option>b</option></select><select id="later" onchange="soon(() => this.value = 'a')"><option>a</option><option>b</option></select>
<iframe srcdoc="<select id='torn' onfocus='frameElement.remove()'><option>a</option><option>b</option></select>"></iframe><select id="shuts" onfocus="this.disabled = true"><option>a</option><option>b</option></select>
<select id="asks" onfocus="this.onfocus = null; confirm('Sure?')"><option>a</option><option>b</option></select><select id="asksLate" onchange="confirm('Sure?')"><option>a</option><option>b</option></select>
<select id="leaves" onchange="location = '/next'"><option>a</option><option>b</option></select>
<script>
// discipline-allow: test-fixed-sleep the page reverts within the 50 ms that the read-back waits
const soon = (run) => setTimeout(run, 10);
document.addEventListener('change', (e) => out.textContent += ' ' + e.target.id + '=' + Array.from(e.target.selectedOptions, (o) => o.index), true);</script>"#;

/// select says what became of the choice: refused before the page saw anything, ok when the page kept it or left with
/// it, unknown when the page put it back or a dialog came between.
#[tokio::test]
async fn select_refuses_what_is_unclear_and_reports_what_the_page_did() {
    let Some(port) = port_or_skip() else { return };
    let (_server, tab) = open_page(&port, LISTS).await;
    let decomposed: String = "한국".nfd().collect();
    let both = json!({"index": 1, "value": "us"});
    let two = json!({"values": ["us", "kr"]});
    let cases = [
        ("#off", json!({"value": "a"}), "field_mismatch"),
        ("#many", json!({"value": "y"}), "field_mismatch"),
        ("#many", json!({"value": "g"}), "field_mismatch"),
        ("#one", json!({"index": 6}), "field_mismatch"),
        ("#one", json!({"label": "none"}), "field_mismatch"),
        ("#one", json!({"label": "Same"}), "ambiguous_option"),
        ("#one", json!({"value": "Atlantis"}), "params_not_allowed"),
        ("#one", json!({"index": 8}), "params_not_allowed"),
        ("#one", both, "params_not_allowed"),
        ("#one", two, "params_not_allowed"),
        ("#many", json!({"values": ["x", "z"]}), "ok"),
        ("#one", json!({"label": "United States"}), "ok"),
        ("#one", json!({"label": decomposed}), "ok"),
        ("#one", json!({"index": 4}), "ok"),
        ("#gone", json!({"value": "b"}), "ok"),
        ("#veiled", json!({"value": "b"}), "ok"),
        ("#anew", json!({"value": "b"}), "ok"),
        ("#speaks", json!({"value": "b"}), "ok"),
        ("#reused", json!({"value": "b"}), "lost_channel"),
        ("#torn", json!({"value": "b"}), "lost_channel"),
        ("#back", json!({"value": "b"}), "lost_channel"),
        ("#later", json!({"value": "b"}), "lost_channel"),
        ("#shuts", json!({"value": "b"}), "lost_channel"),
        ("#asks", json!({"value": "b"}), "lost_channel"),
        ("#asksLate", json!({"value": "b"}), "lost_channel"),
    ];
    let cases = cases.map(|(id, mut op, expected)| {
        op["op"] = json!("select");
        op["target"] = selector(id);
        (op, expected)
    });
    assert_outcomes(&port, &tab, cases).await;
    let log = "log: many=0,3 one=1 one=2 one=4 gone=1 veiled=1 anew=1 speaks=1 reused=1 back=1 later=1 asksLate=1";
    let text = page_text(&port, &tab).await;
    assert!(text.contains(log) && !text.contains("shuts="), "{text}");
    let leaves = json!({"op": "select", "target": selector("#leaves"), "value": "b"});
    ok_parts(run_op(&port, &tab, leaves).await);
    port.shutdown().await;
}

const FIELDS: &str = r#"<!doctype html><p id="out">log:</p>
<input id="plain" value="old text"><textarea id="area">one
two</textarea><input id="mail" type="email" value="a@b.c"><label id="tag">Name <input id="named" value="old"></label>
<div id="rich" contenteditable><b>old</b> text</div><input id="late" readonly value="old" onfocus="this.readOnly = false"><input id="same" value="new">
<input id="cut" maxlength="3" value="old"><input id="caps" value="old" oninput="this.value = this.value.toUpperCase()">
<input id="keeps" value="old" onbeforeinput="event.preventDefault()"><input id="back" value="old" oninput="soon(() => this.value = 'old')">
<input id="adds" value="old" oninput="this.value = 'old' + this.value"><input id="wipes" value="old" oninput="this.value = ''">
<input id="off" disabled value="old"><input id="box" type="checkbox"><input id="day" type="date"><select id="list"><option>a</option></select>
<div id="form" contenteditable>old <input value="x"></div><div class="cm-editor"><div id="code" contenteditable>old</div></div>
<input id="secret" type="password" value="old"><input id="turns" value="old" onfocus="this.type = 'password'">
<input id="slips" value="old"><div id="nest" contenteditable>old <b contenteditable="false">x <i contenteditable>y</i></b></div><input id="moves" value="old" onfocus="plain.focus()"><input id="asks" value="old" onclick="confirm('Sure?')">
<iframe srcdoc="<input id='inner' value='old' oninput='parent.out.textContent += ` inner=` + this.value'><script>addEventListener('beforeinput', () => inner.setSelectionRange(3, 3), true)</script>"></iframe>
<div id="slides" contenteditable>old</div><iframe id="ad"></iframe><input id="ads" value="old" oninput="ad.src = 'data:text/html,ad'"><input id="louds" value="old" oninput="this.value = 'OLD' + this.value.toUpperCase()">
<script>
// discipline-allow: test-fixed-sleep the page reverts within the 50 ms that the read-back waits
const soon = (run) => setTimeout(run, 10);
addEventListener('beforeinput', (e) => { if (e.target === slips) slips.setSelectionRange(3, 3); if (e.target === slides) getSelection().collapseToEnd(); }, true);
document.addEventListener('input', (e) => out.textContent += ' ' + e.target.id + '=' + (e.target.value ?? e.target.innerText), true);</script>"#;

/// replace says what became of the text: refused before the click, unknown when the page did not take it, and ok only
/// when the field holds something new.
#[tokio::test]
async fn replace_writes_the_whole_field_or_says_that_it_did_not() {
    let Some(port) = port_or_skip() else { return };
    let (_server, tab) = open_page(&port, FIELDS).await;
    let cases = [
        ("#ads", "new", "ok"),
        ("#plain", "new", "ok"),
        ("#plain", "", "ok"),
        ("#area", "1\r\n2", "ok"),
        ("#mail", "x@y.z", "ok"),
        ("#tag", "new", "ok"),
        ("#rich", "new words", "ok"),
        ("#rich", "", "ok"),
        ("#late", "new", "ok"),
        ("#same", "new", "ok"),
        ("#cut", "longer", "differs"),
        ("#caps", "new", "differs"),
        ("#keeps", "new", "lost_channel"),
        ("#back", "new", "lost_channel"),
        ("#adds", "new", "lost_channel"),
        ("#wipes", "new", "lost_channel"),
        ("#slips", "new", "lost_channel"),
        ("#slips", "", "lost_channel"),
        ("#slides", "a\nb", "lost_channel"),
        ("#inner", "new", "lost_channel"),
        ("#louds", "new", "lost_channel"),
        ("#nest", "new", "field_mismatch"),
        ("#off", "new", "field_mismatch"),
        ("#box", "new", "field_mismatch"),
        ("#day", "new", "field_mismatch"),
        ("#list", "new", "field_mismatch"),
        ("#form", "new", "field_mismatch"),
        ("#code", "new", "field_mismatch"),
        ("#secret", "new", "redaction_refused"),
        ("#turns", "new", "redaction_refused"),
        ("#moves", "new", "focus_mismatch"),
        ("#asks", "new", "lost_channel"),
    ];
    let cases = cases.map(|(id, text, expected)| {
        let target = selector(id);
        (
            json!({"op": "type_text", "target": target, "text": text, "replace": true}),
            expected,
        )
    });
    assert_outcomes(&port, &tab, cases).await;
    let text = page_text(&port, &tab).await;
    for wrote in [
        "plain=new",
        "area=1",
        "mail=x@y.z",
        "named=new",
        "rich=new words",
        "late=new",
        "cut=lon",
    ] {
        assert!(text.contains(wrote), "{wrote}: {text}");
    }
    for untouched in [
        "keeps=", "slips=", "slides=", "inner=", "secret=", "turns=", "moves=", "asks=", "form=",
        "code=",
    ] {
        assert!(!text.contains(untouched), "{untouched}: {text}");
    }
    port.shutdown().await;
}

const PASTES: &str = r#"<!doctype html><p id="out">log:</p><input id="plain" value="ab">
<input id="takes" value="ab" onpaste="event.preventDefault(); this.value += event.clipboardData.getData('text/plain')">
<input id="adds" value="ab" onpaste="this.value += '+'"><textarea id="gaps"></textarea><input id="kept" value="X1" onpaste="event.preventDefault(); this.value = 'X'"><input id="loud" value="ab" onpaste="event.preventDefault(); this.value = '#'"><input id="eats" value="ab" onpaste="event.preventDefault()">
<div id="rich" contenteditable>ab</div><div id="html" contenteditable onpaste="event.preventDefault(); this.innerHTML = event.clipboardData.getData('text/html')">ab</div>
<div class="cm-editor" id="code"><div contenteditable onpaste="event.preventDefault(); this.textContent = 'code:' + event.clipboardData.getData('text/plain')">ab</div></div>
<input id="secret" type="password"><input id="turns" value="zz" onfocus="this.type = 'password'"><input id="leaves" value="ab" onpaste="secret.focus()">
<input id="slips" value="ab"><input id="off" disabled><input id="box" type="checkbox"><button id="go">Go</button><input id="asks" value="ab" onpaste="confirm('Sure?')">
<script>addEventListener('beforeinput', (e) => { if (e.target === slips) secret.focus(); }, true);
document.addEventListener('paste', (e) => out.textContent += ' event:' + e.target.id, true);
const show = () => Array.from(document.querySelectorAll('input:not([type=checkbox]), textarea, [contenteditable]'), (at) => (at.id || 'code') + '=' + (at.value ?? at.innerHTML)).join(' ');</script>"#;

/// paste hands the page its event first, inserts only what the page left alone, and never touches a secret field.
#[tokio::test]
async fn paste_goes_in_once_or_says_that_it_did_not() {
    let Some(port) = port_or_skip() else { return };
    let (_server, tab) = open_page(&port, PASTES).await;
    let lines = "<title>no</title><p class='[&>p]'>one</p>\n<p>2 < 3</p>a<br><br>b<table><tr><td>c<td>&amp;d</table>";
    let cases = [
        ("#plain", "X", "ok"),
        ("", "X", "ok"),
        ("#plain", "<img>", "lost_channel"),
        ("#gaps", lines, "ok"),
        ("#takes", "X", "ok"),
        ("#adds", "X", "ok"),
        ("#loud", "X", "differs"),
        ("#kept", "X", "differs"),
        ("#rich", "<b>X</b>y", "ok"),
        ("#html", "<b>X</b>y", "ok"),
        ("#code", "X", "ok"),
        ("#eats", "X", "lost_channel"),
        ("#leaves", "X", "lost_channel"),
        ("#slips", "X", "lost_channel"),
        ("#turns", "X", "redaction_refused"),
        ("", "X", "redaction_refused"),
        ("#secret", "X", "redaction_refused"),
        ("#off", "X", "field_mismatch"),
        ("#box", "X", "field_mismatch"),
        ("#go", "X", "field_mismatch"),
        ("#asks", "X", "lost_channel"),
    ];
    let cases = cases.map(|(id, text, expected)| {
        let mut op = json!({"op": "paste", "text": text, "html": text.starts_with('<')});
        if !id.is_empty() {
            op["target"] = selector(id);
        }
        (op, expected)
    });
    assert_outcomes(&port, &tab, cases).await;
    let read = json!({"op": "evaluate", "expression": "out.textContent + ' ' + show()"});
    let (_, value) = ok_parts(run_op(&port, &tab, read).await);
    let text = value.unwrap().to_string();
    for holds in [
        "plain=abXX",
        "takes=abX",
        "adds=ab+X",
        r"gaps=one\n2 < 3\na\n\nb\nc\t&d",
        "eats=ab",
        "rich=abXy",
        "html=<b>X</b>y",
        "code=code:X",
        "secret= ",
        "slips=ab ",
        "leaves=ab ",
    ] {
        assert!(text.contains(holds), "{holds}: {text}");
    }
    for quiet in ["event:secret", "event:turns", "event:off", "event:box"] {
        assert!(!text.contains(quiet), "{quiet}: {text}");
    }
    // A site that forbids parsing HTML from text still gets the paste.
    let strict = r#"<meta http-equiv="Content-Security-Policy" content="require-trusted-types-for 'script'"><textarea id="to" oninput="if (this.value !== '1 < 2\u2014x\n3') this.value = ''"></textarea>"#;
    let (_strict, tab) = open_page(&port, strict).await;
    let op = json!({"op": "paste", "target": selector("#to"), "text": "<b title='>'>1 &lt; 2&#x2014;x</b><p>3", "html": true});
    assert_outcomes(&port, &tab, [(op, "ok")]).await;
    port.shutdown().await;
}

const FRAME_HOLDER: &str = r#"<!doctype html><body style="margin:0">
<iframe src="__CROSS__/frame" style="position:absolute;left:50px;top:50px;width:400px;height:200px"></iframe>
<iframe src="/frame?name=same" style="position:absolute;left:500px;top:50px;width:400px;height:200px"></iframe>
<div id="modal" hidden style="position:fixed;inset:0;background:rgba(0,0,0,.4)"></div></body>"#;
const FRAME_BUTTON: &str = r#"<!doctype html><body style="margin:0"><button style="position:absolute;left:20px;top:20px;width:160px;height:40px"
 onclick="this.textContent=who+' clicked'"></button>
<div class="ace_editor" style="position:absolute;top:80px;width:200px;height:60px"><textarea id="keys" oninput="document.querySelector('button').textContent=who+' typed'" style="position:absolute;z-index:-1"></textarea>
<div style="height:60px" onmousedown="event.preventDefault(); keys.focus()">code</div></div>
<script>var who = location.search.includes('same') ? 'Same' : 'Cross'; document.querySelector('button').textContent = who + ' go'; keys.ariaLabel = who + ' code';</script></body>"#;

/// A dialog of the page around a frame covers what is inside the frame, whichever process the frame runs in. Without
/// the dialog, the input scrolls to a frame below the fold.
#[tokio::test]
async fn a_layer_of_the_parent_page_covers_targets_inside_its_frames() {
    let Some(port) = port_or_skip() else { return };
    for cross_host in [Some("localhost"), None] {
        let (_servers, address) = framed(cross_host, FRAME_HOLDER, FRAME_BUTTON).await;
        let tab = open(&port, &address).await;
        for (label, after) in [
            ("Same go", "Same clicked"),
            ("Same code", "Same typed"),
            ("Cross go", "Cross clicked"),
            ("Cross code", "Cross typed"),
        ] {
            let target = ref_to(&port, &tab, label).await;
            let show = |hidden: bool| json!({"op": "evaluate", "expression": format!("document.getElementById('modal').hidden = {hidden}; scrollTo(0, 0); for (const f of document.querySelectorAll('iframe')) f.style.top = {hidden} ? '1500px' : '50px'")});
            ok_parts(run_op(&port, &tab, show(false)).await);
            let input = if after.ends_with("typed") {
                json!({"op": "type_text", "target": target, "text": "X"})
            } else {
                json!({"op": "click", "target": target})
            };
            assert_refusal(&port, &tab, input.clone(), "occluded").await;
            ok_parts(run_op(&port, &tab, show(true)).await);
            ok_parts(run_op(&port, &tab, input).await);
            ref_to(&port, &tab, after).await;
        }
    }
    port.shutdown().await;
}

const DRAG_PAGE: &str = r#"<!doctype html><body style="margin:0">
<div id="card" draggable="true" style="position:absolute;left:20px;top:20px;width:100px;height:60px;background:#cdf">Card one</div>
<div id="stuck" draggable="true" style="position:absolute;left:20px;top:120px;width:100px;height:60px;background:#fdc">Card two</div>
<div id="slot" style="position:absolute;left:400px;top:20px;width:200px;height:200px;background:#eee">Slot</div>
<button id="after" style="position:absolute;left:20px;top:220px" onclick="out.textContent+=' after-click'">After</button>
<p id="out" style="position:absolute;left:20px;top:300px">log:</p>
<script>
const say = (what) => out.textContent += ' ' + what;
addEventListener('mousedown', (e) => say('down' + e.buttons));
card.addEventListener('dragstart', (e) => { say('start');
  e.dataTransfer.setData('text/plain', 'card-1'); e.dataTransfer.setData('text/uri-list', 'https://secret.example/');
  e.dataTransfer.setData('application/x-card', 'one'); });
stuck.addEventListener('dragstart', (e) => e.preventDefault());
slot.addEventListener('dragenter', (e) => { e.preventDefault(); say('enter'); });
slot.addEventListener('dragover', (e) => { e.preventDefault(); });
slot.addEventListener('drop', (e) => { e.preventDefault();
  say('drop:' + e.dataTransfer.getData('text/plain') + ':' + e.dataTransfer.files.length + ':uri=' + e.dataTransfer.getData('text/uri-list') + ';'); });
</script></body>"#;

/// An HTML5 drag starts in the page and drops its text on the target, without the source's links or files.
#[tokio::test]
async fn a_drag_of_an_html5_source_drops_its_text_on_the_target() {
    let Some(port) = port_or_skip() else { return };
    let (_server, tab) = open_page(&port, DRAG_PAGE).await;
    let drag = |from: &str| json!({"op": "drag", "from": selector(from), "to": selector("#slot")});
    ok_parts(run_op(&port, &tab, drag("#card")).await);
    let logged = read_until(&port, &tab, "log: down1 start enter drop:card-1:0:uri=;").await;
    assert!(logged, "{}", page_text(&port, &tab).await);
    // Nothing is held or intercepted afterwards: an ordinary click works.
    ok_parts(run_op(&port, &tab, click_on("#after")).await);
    assert!(read_until(&port, &tab, "after-click").await);
    // The browser reports no drag for a source whose page cancels dragstart: its own text is dropped.
    ok_parts(run_op(&port, &tab, drag("#stuck")).await);
    let logged = read_until(&port, &tab, "drop:Card two:0:uri=;").await;
    assert!(logged, "{}", page_text(&port, &tab).await);
    port.shutdown().await;
}

const FORM_PAGE: &str = r#"<!doctype html><body style="margin:0">
<input id="box" type="checkbox" value="keep"><input id="send" type="button" value="keep">
<div class="CodeMirror"><textarea id="code" style="width:200px;height:60px"></textarea></div>
<input id="mail" type="email" value="a@example.test"><input id="words" value="alpha beta">
<input id="day" type="date" value="2026-12-27"><input id="clock" type="time" value="09:30"><input id="count" type="number" value="3">
<p id="out">log:</p><script>
for (const e of [day, clock, count]) e.addEventListener('input', () => out.textContent += ' ' + e.id + '=' + e.value);
code.addEventListener('keydown', (e) => { if (e.key === 'Enter') out.textContent += ' editor-enter'; });
box.addEventListener('input', () => out.textContent += ' box-input');
</script></body>"#;

/// set_value refuses controls without a text value, and a date, time or number its field would throw away. It types into
/// code editors, whose textarea only catches keys. select_text refuses inputs without a text selection.
#[tokio::test]
async fn set_value_and_select_text_refuse_what_the_field_cannot_hold() {
    let Some(port) = port_or_skip() else { return };
    let (_server, tab) = open_page(&port, FORM_PAGE).await;
    let set =
        |id: &str, text: &str| json!({"op": "set_value", "target": selector(id), "text": text});
    for (id, text) in [
        ("#box", "changed"),
        ("#send", "changed"),
        ("#day", "12/27/2026"),
        ("#day", "2026-02-30"),
        ("#clock", "25:00"),
        ("#count", "many"),
    ] {
        assert_refusal(&port, &tab, set(id, text), "field_mismatch").await;
    }
    for (id, text) in [("#day", "2027-01-02"), ("#clock", "10:15"), ("#day", "")] {
        ok_parts(run_op(&port, &tab, set(id, text)).await);
    }
    // No refused value reached its field first.
    assert!(read_until(&port, &tab, "log: day=2027-01-02 clock=10:15 day=").await);
    let typed = json!({"op": "set_value", "target": selector("#code"), "text": "one\ntwo"});
    ok_parts(run_op(&port, &tab, typed).await);
    assert!(read_until(&port, &tab, "editor-enter").await);
    assert!(!page_text(&port, &tab).await.contains("box-input"));
    let select =
        |id: &str, text: &str| json!({"op": "select_text", "target": selector(id), "text": text});
    assert_refusal(&port, &tab, select("#mail", "example"), "field_mismatch").await;
    ok_parts(run_op(&port, &tab, select("#words", "beta")).await);
    port.shutdown().await;
}

const TYPING_PAGE: &str = r#"<!doctype html><body style="margin:0"><input id="covered"><div id="rich" contenteditable>rich</div>
<div id="modal" style="position:absolute;left:0;top:0;width:100%;height:60px;background:#ccc"></div><input id="other" style="margin-top:80px">
<input id="robbed" onfocus="other.focus()"><div id="robbedRich" contenteditable onfocus="other.focus()">rich</div>
<div style="position:relative"><input id="named" style="width:200px"><label for="named" style="position:absolute;left:0;top:0;width:200px;height:20px">Name</label></div>
<div class="CodeMirror" style="position:relative;height:60px;background:#eee" onmousedown="event.preventDefault(); requestAnimationFrame(() => clipped.focus())"><div style="overflow:hidden;position:relative;width:3px;height:0"><textarea id="clipped" style="position:absolute;width:30px;height:16px"></textarea></div></div>
<div class="monaco-editor" style="position:relative;height:60px" onmousedown="event.preventDefault(); find.focus()"><textarea id="behind" style="position:absolute;left:9px;top:9px;z-index:-1"></textarea><input id="find" style="height:50px;width:300px"></div>
<div class="monaco-editor" style="position:relative;height:60px"><textarea id="catcher" style="position:absolute;left:9px;top:9px;z-index:-1"></textarea>
<div style="height:60px" onmousedown="event.preventDefault(); catcher.focus()">code</div></div><div id="open"></div><div id="shut"></div>
<p id="out">log:</p><script>
open_ = document.getElementById('open').attachShadow({mode: 'open'}); open_.innerHTML = '<input id="deep">';
const root = shut.attachShadow({mode: 'closed'}); root.innerHTML = '<input id="shutIn" aria-label="Shut words">';
modal.onmousedown = (e) => { e.preventDefault(); other.focus(); };
for (const at of [document, root]) at.addEventListener('input', (e) => { const t = e.composedPath()[0]; if (t.id !== 'shut') out.textContent += ' ' + t.id + '=' + (t.value ?? t.textContent); });
</script></body>"#;

/// Typed text needs a click that reaches its target and a focus that stays there. Otherwise no key goes out, so
/// nothing lands in the field that has the focus instead.
#[tokio::test]
async fn text_goes_only_where_its_click_lands_and_the_focus_stays() {
    let Some(port) = port_or_skip() else { return };
    let (_server, tab) = open_page(&port, TYPING_PAGE).await;
    let shut = ref_to(&port, &tab, "Shut words").await;
    let cases = [
        ("type_text", selector("#covered"), "occluded"),
        ("set_value", selector("#rich"), "occluded"),
        ("type_text", selector("#robbed"), "focus_mismatch"),
        ("set_value", selector("#robbedRich"), "focus_mismatch"),
        ("type_text", selector("#behind"), "focus_mismatch"),
        ("type_text", selector("#catcher"), "ok"),
        ("type_text", selector("#clipped"), "ok"),
        ("type_text", selector("#named"), "ok"),
        ("type_text", selector("#deep"), "ok"),
        ("type_text", shut, "ok"),
    ]
    .map(|(op, target, expected)| (json!({"op": op, "target": target, "text": "X"}), expected));
    assert_outcomes(&port, &tab, cases).await;
    let typed = "log: catcher=X clipped=X named=X deep=X shutIn=X";
    assert!(read_until(&port, &tab, typed).await);
    port.shutdown().await;
}

const CLOSED_PAGE: &str = r#"<!doctype html><body style="margin:0"><div id="host"></div><p id="out">log:</p><script>
const root = document.getElementById('host').attachShadow({mode: 'closed'});
root.innerHTML = '<select aria-label="Closed pick"><option value="a">Alpha</option><option value="b">Beta</option></select>'
  + '<input type="checkbox" aria-label="Closed box"><input aria-label="Closed words" value="alpha beta">';
root.querySelector('select').onchange = (e) => out.textContent += ' picked:' + e.target.value;
root.querySelector('[type=checkbox]').onchange = (e) => out.textContent += ' box:' + e.target.checked;
root.querySelector('[aria-label="Closed words"]').addEventListener('select', (e) => out.textContent += ' sel:' + e.target.selectionStart + '-' + e.target.selectionEnd);
</script></body>"#;

/// Elements of a closed shadow root take select, select_text and checked clicks like any other.
#[tokio::test]
async fn closed_shadow_controls_take_select_select_text_and_checked() {
    let Some(port) = port_or_skip() else { return };
    let (_server, tab) = open_page(&port, CLOSED_PAGE).await;
    let pick = ref_to(&port, &tab, "Closed pick").await;
    let boxed = ref_to(&port, &tab, "Closed box").await;
    let words = ref_to(&port, &tab, "Closed words").await;
    for op in [
        json!({"op": "select", "target": pick, "label": "Beta"}),
        json!({"op": "select_text", "target": words, "text": "beta"}),
    ] {
        ok_parts(run_op(&port, &tab, op).await);
    }
    let check = json!({"op": "click", "target": boxed, "checked": true});
    let value = ok_parts(run_op(&port, &tab, check.clone()).await)
        .1
        .unwrap();
    assert_eq!(value["pressed"], true, "{value}");
    assert_eq!(value["checked"], true, "{value}");
    let (_, again) = ok_parts(run_op(&port, &tab, check).await);
    assert_eq!(again.unwrap()["pressed"], json!(false));
    for wanted in ["picked:b", "box:true", "sel:6-10"] {
        assert!(read_until(&port, &tab, wanted).await, "{wanted}");
    }
    // A ref the last observation did not hand out stays closed.
    let foreign = json!({"kind": "ref", "elementRef": {"backendNodeId": 1_999_999_999u64}});
    let refused = json!({"op": "select", "target": foreign, "label": "Beta"});
    assert_refusal(&port, &tab, refused, "field_mismatch").await;
    port.shutdown().await;
}

const CHECKED_PAGE: &str = r#"<!doctype html><body style="margin:0">
<input id="plain" type="checkbox"><input id="shy" type="checkbox"><input id="never" type="checkbox"><input id="veils" type="checkbox"><p id="out">log:</p><script>
let shyClicks = 0, neverClicks = 0;
shy.addEventListener('click', (e) => { if (++shyClicks === 1) e.preventDefault(); });
veils.onclick = () => { document.body.insertAdjacentHTML('beforeend', '<div style="position:fixed;inset:0;background:#ccc"></div>'); return false; };
never.addEventListener('click', (e) => { neverClicks++; e.preventDefault(); out.textContent = 'log: never:' + neverClicks; });
</script></body>"#;

/// A checked click answers the state it read back: untouched when it already matched, clicked a second time when the
/// first click did not take, and a suspected no-op when the page keeps cancelling it.
#[tokio::test]
async fn a_checked_click_reads_its_state_back_and_retries_once() {
    let Some(port) = port_or_skip() else { return };
    let (_server, tab) = open_page(&port, CHECKED_PAGE).await;
    let set = |id: &str, checked: bool| json!({"op": "click", "target": selector(id), "checked": checked});
    for (id, checked, pressed) in [
        ("#plain", false, false),
        ("#plain", true, true),
        ("#plain", true, false),
        ("#shy", true, true),
    ] {
        let (_, value) = ok_parts(run_op(&port, &tab, set(id, checked)).await);
        let value = value.unwrap_or_default();
        assert_eq!(value["pressed"], pressed, "{id} {value}");
        assert_eq!(value["checked"], checked, "{id} {value}");
        assert!(value.get("suspected_noop").is_none(), "{id} {value}");
    }
    for id in ["#never", "#veils"] {
        let mut value = value_of(&port, &tab, set(id, true)).await;
        let states = ["pressed", "checked", "suspected_noop"].map(|key| value[key].take());
        assert_eq!(states, [json!(true), json!(false), json!(true)], "{id}");
    }
    assert!(read_until(&port, &tab, "never:2").await);
    port.shutdown().await;
}

const PIERCE_PAGE: &str = r#"<!doctype html><body style="margin:0"><div id="host"></div>
<button class="twice" onclick="out.textContent+=' top'">Top</button>
<iframe src="/frame" style="width:300px;height:120px"></iframe><p id="out">log:</p><script>
const root = document.getElementById('host').attachShadow({mode: 'open'});
root.innerHTML = '<button class="twice">Shadow twice</button><div id="deeper"></div>';
root.querySelector('.twice').onclick = () => out.textContent += ' wrong';
const inner = root.getElementById('deeper').attachShadow({mode: 'open'});
inner.innerHTML = '<button id="deep">Deep</button>';
inner.getElementById('deep').onclick = () => out.textContent += ' deep';
</script></body>"#;

/// A CSS selector finds an element of an open shadow root or a same-origin frame when the page itself has none.
#[tokio::test]
async fn a_selector_falls_back_to_open_shadow_roots_and_same_origin_frames() {
    let Some(port) = port_or_skip() else { return };
    let inside = r#"<body><button id="framed" onclick="parent.out.textContent+=' framed'">Framed</button></body>"#;
    let (_servers, address) = framed(None, PIERCE_PAGE, inside).await;
    let tab = open(&port, &address).await;
    for id in [".twice", "#deep", "#framed"] {
        let click = json!({"op": "click", "target": selector(id), "timeoutMs": 5000});
        ok_parts(run_op(&port, &tab, click).await);
    }
    let logged = read_until(&port, &tab, "log: top deep framed").await;
    assert!(logged, "{}", page_text(&port, &tab).await);
    assert_refusal(&port, &tab, click_on("#nowhere"), "field_mismatch").await;
    assert_refusal(&port, &tab, click_on("<<bad"), "field_mismatch").await;
    port.shutdown().await;
}
const WINDING_PAGE: &str = r#"<!doctype html><html style="scroll-behavior:smooth"><body style="margin:0;height:5000px">
<p style="width:120px;margin:20px">Read <a id="wrapped" href="javascript:void 0" onclick="log.textContent+=' wrapped'">a link that wraps over several short lines of text</a> now</p>
<div style="pointer-events:none;position:absolute;left:0;top:0;width:400px;height:400px"></div>
<button id="icon" style="position:absolute;left:20px;top:250px;width:40px;height:40px" onclick="log.textContent+=' icon'"><svg width="24" height="24"><rect width="24" height="24"/></svg></button>
<button id="far" style="position:absolute;left:20px;top:3000px" onclick="log.textContent+=' far'">Far</button>
<div id="list" style="position:absolute;left:300px;top:200px;width:200px;height:120px;overflow:auto">
<div style="position:sticky;top:0;height:40px;background:#eee">Head</div>
<button id="row" style="display:block;margin-top:0;height:30px;width:100px" onclick="log.textContent+=' row'">Row</button><div style="height:900px"></div></div>
<div id="from" draggable="true" style="position:absolute;left:20px;top:1500px;width:80px;height:40px;background:#cdf">Low card</div>
<div id="to" style="position:absolute;left:300px;top:1800px;width:80px;height:40px;background:#eee">Low slot</div>
<div id="log" style="position:fixed;right:0;bottom:0">log:</div><script>
to.ondragover = (e) => e.preventDefault();
to.ondrop = (e) => { e.preventDefault(); log.textContent += ' dropped:' + e.dataTransfer.getData('text/plain') + ';'; };
from.ondragstart = (e) => e.dataTransfer.setData('text/plain', 'low');
list.scrollTop = 20;
</script></body></html>"#;

/// Ordinary targets the hit test must let through: wrapped links, icons, a layer without pointer events, a page
/// that scrolls smoothly, a row under its list's sticky head. A drag starts where the source is once both ends
/// were scrolled.
#[tokio::test]
async fn ordinary_targets_still_take_clicks_and_drags_after_scrolling() {
    let Some(port) = port_or_skip() else { return };
    let (_server, tab) = open_page(&port, WINDING_PAGE).await;
    for id in ["#wrapped", "#icon", "#row", "#far"] {
        ok_parts(run_op(&port, &tab, click_on(id)).await);
    }
    let drag = json!({"op": "drag", "from": selector("#from"), "to": selector("#to")});
    ok_parts(run_op(&port, &tab, drag).await);
    let logged = read_until(&port, &tab, "log: wrapped icon row far dropped:low;").await;
    assert!(logged, "{}", page_text(&port, &tab).await);
    port.shutdown().await;
}

/// A selector reaches into a same-origin frame only when an observation shows that frame. A sign-in host's frames
/// are withheld there.
#[tokio::test]
async fn a_selector_does_not_reach_into_a_frame_an_observation_withholds() {
    let Some(port) = port_or_skip() else { return };
    let page = r#"<body><iframe src="/frame"></iframe><p>Page</p></body>"#;
    let inside = r#"<body><button id="inside">Inside</button></body>"#;
    let (servers, _) = framed(None, page, inside).await;
    for (host, wanted) in [
        ("app.localhost", "ok"),
        ("login.localhost", "field_mismatch"),
    ] {
        let tab = open(&port, &format!("http://{host}:{}/", servers[0].port)).await;
        // Asked with evaluate: Chrome may count reading a frame's document as a side effect, which wait_for_function refuses.
        let framed = json!({"op": "evaluate", "expression": "document.querySelector('iframe')?.contentDocument?.getElementById('inside') ? 'frame-loaded' : ''"});
        let loaded = eventually(|| async {
            let (_, value) = ok_parts(run_op(&port, &tab, framed.clone()).await);
            value.is_some_and(|value| value.to_string().contains("frame-loaded"))
        });
        assert!(loaded.await, "{host}: the frame did not load");
        assert_outcomes(&port, &tab, [(click_on("#inside"), wanted)]).await;
    }
    port.shutdown().await;
}

/// What a checked click cannot read back it does not claim: a control that leads to another page says nothing about
/// a control of that page with the same selector.
#[tokio::test]
async fn a_checked_click_that_leaves_the_page_reads_nothing_from_the_next_one() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|path: &str| {
        let body = if path == "/next" {
            r#"<body><input id="box" type="checkbox" onclick="out.textContent='touched'"><p id="out">Next</p></body>"#
        } else {
            r#"<body><input id="box" type="checkbox" onclick="event.preventDefault(); location.href='/next'"></body>"#
        };
        ("text/html".to_owned(), Vec::new(), body.to_owned())
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    let set = json!({"op": "click", "target": selector("#box"), "checked": true});
    let value = ok_parts(run_op(&port, &tab, set).await).1.unwrap();
    assert_eq!(value["pressed"], json!(true), "{value}");
    let claimed = value.get("checked").or(value.get("suspected_noop"));
    assert!(claimed.is_none(), "{value}");
    assert!(read_until(&port, &tab, "Next").await);
    port.shutdown().await;
}

/// A browser with one drag source. It refuses to intercept drags, or reports one at the first move with the button
/// down and then fails at dragOver.
struct DragBrowser {
    source: Value,
    intercepts: bool,
    browser: std::sync::OnceLock<std::sync::Weak<crate::direct_cdp::browser::Browser>>,
    sent: std::sync::Mutex<Vec<String>>,
}

impl DragBrowser {
    fn emit(&self, method: &str, params: Value) {
        let browser = self.browser.get().and_then(std::sync::Weak::upgrade);
        let target = CdpTarget::session("sess-1");
        let method = method.to_owned();
        let event = TransportEvent::Cdp {
            target,
            method,
            params,
        };
        handle_transport_event(&browser.unwrap(), event);
    }

    fn navigate(&self, loader: &str) {
        let frame =
            json!({"id": "main-frame-1", "loaderId": loader, "url": "https://app.example/"});
        self.emit("Page.frameNavigated", json!({"frame": frame}));
    }
}

#[async_trait::async_trait]
impl CdpTransport for DragBrowser {
    async fn call(
        &self,
        _target: &CdpTarget,
        method: &str,
        params: Value,
        _deadline: Instant,
    ) -> Result<Value, CdpError> {
        let what = params["type"].as_str().unwrap_or(method).to_owned();
        self.sent.lock().unwrap().push(what);
        match method {
            "Input.dispatchMouseEvent"
                if self.intercepts && params["buttons"] == 1 && params["type"] == "mouseMoved" =>
            {
                let data = json!({"items": [{"mimeType": "text/plain", "data": "card"}], "dragOperationsMask": 1});
                self.emit("Input.dragIntercepted", json!({"data": data}));
                Ok(json!({}))
            }
            "Input.dispatchDragEvent" if params["type"] == "dragOver" => Err(CdpError::Closed),
            "Input.setInterceptDrags" if !self.intercepts => Err(CdpError::Protocol {
                code: -32601,
                message: "not found".to_owned(),
            }),
            "Page.createIsolatedWorld" => Ok(json!({"executionContextId": 9})),
            "Runtime.callFunctionOn" => {
                // The page leaves while the target is scrolled into view.
                if params["functionDeclaration"] == crate::direct_cdp::scripts::CENTER_BY_ID_FN {
                    self.navigate("loader-2");
                }
                Ok(json!({"result": {"value": self.source}}))
            }
            _ => Ok(json!({})),
        }
    }

    fn is_closed(&self) -> bool {
        false
    }

    async fn close(&self) {}
}

fn point(x: i32) -> Value {
    json!({"kind": "point", "point": {"x": x, "y": 10}})
}

/// Drags from a target to a point in a page with that source; answers the outcome and what was sent.
async fn drag_in(from: Value, source: Value, intercepts: bool) -> (Value, Vec<String>) {
    let transport = Arc::new(DragBrowser {
        source,
        intercepts,
        browser: Default::default(),
        sent: Default::default(),
    });
    let (browser, context, _events) = make_test_browser(transport.clone(), Vec::new()).await;
    transport.browser.set(Arc::downgrade(&browser)).unwrap();
    insert_tab(&browser, &context, "https://app.example/");
    let handle = TabHandle {
        browser,
        tab_id: "tab-1".to_owned(),
        session_id: "sess-1".to_owned(),
        external_tab_id: None,
        request_id: "req-1".to_owned(),
        deadline: Instant::now() + std::time::Duration::from_secs(10),
        frame: None,
    };
    transport.navigate("loader-1");
    let request = json!({"from": from, "to": point(200)});
    let outcome = run(&handle, "drag", request.as_object().unwrap(), &[]).await;
    let sent = transport.sent.lock().unwrap().clone();
    (outcome, sent)
}

/// Without interception the browser would carry a source's links and files itself, selected text included, so no drag
/// is started.
#[tokio::test]
async fn nothing_is_pressed_when_the_browser_cannot_intercept_drags() {
    for source in [json!({"text": "card"}), Value::Null] {
        let (outcome, sent) = drag_in(point(10), source.clone(), false).await;
        assert_eq!(outcome, refused("unsupported_op"), "{source}");
        assert!(!sent.iter().any(|m| m == "mousePressed"), "{sent:?}");
    }
}

#[tokio::test]
async fn an_input_never_reaches_the_next_document() {
    let target = json!({"kind": "ref", "elementRef": {"backendNodeId": 7}});
    let (outcome, sent) =
        drag_in(target, json!({"x": 10, "y": 10, "state": "visible"}), true).await;
    assert_eq!(outcome["reason"], "stale_reference", "{outcome} {sent:?}");
    let pressed = sent.iter().any(|what| what.starts_with("mouse"));
    assert!(!pressed, "{sent:?}");
}

/// A drag that fails on its way to the drop is cancelled, and interception goes off after it.
#[tokio::test]
async fn an_intercepted_drag_that_never_drops_is_cancelled() {
    let (outcome, sent) = drag_in(point(10), json!({"text": "card"}), true).await;
    assert_eq!(outcome["kind"], "unknown");
    let end = &sent[sent.len() - 3..];
    assert_eq!(end, ["dragOver", "dragCancel", "Input.setInterceptDrags"]);
}

/// Drags inside a cross-origin frame are intercepted the same, whichever process the frame runs in.
#[tokio::test]
async fn a_drag_inside_a_cross_origin_frame_drops_without_links() {
    let Some(port) = port_or_skip() else { return };
    for cross_host in [Some("localhost"), None] {
        let (_servers, address) = framed(
            cross_host,
            r#"<body style="margin:0"><iframe src="__CROSS__/frame" style="position:absolute;left:30px;top:30px;width:700px;height:400px"></iframe></body>"#,
            DRAG_PAGE,
        )
        .await;
        let tab = open(&port, &address).await;
        let from = ref_to(&port, &tab, "Card one").await;
        let to = ref_to(&port, &tab, "Slot").await;
        ok_parts(run_op(&port, &tab, json!({"op": "drag", "from": from, "to": to})).await);
        ref_to(&port, &tab, "drop:card-1:0:uri=;").await;
    }
    port.shutdown().await;
}

#[tokio::test]
async fn a_checked_retry_does_not_press_a_replacement_control() {
    let Some(port) = port_or_skip() else { return };
    let (_server, tab) = open_page(
        &port,
        r#"<!doctype html><input id="choice" type="checkbox"><p id="out">initial</p><script>document.addEventListener('click', ({target}) => {
        if (target.id !== 'choice') return; if (out.textContent !== 'initial') return void (out.textContent = 'duplicate');
        target.replaceWith(target.cloneNode()); document.querySelector('#choice').checked = false; out.textContent = 'replaced'; });</script>"#,
    )
    .await;
    let request = json!({"op":"click","target":selector("#choice"),"checked":true});
    ok_parts(run_op(&port, &tab, request).await);
    let text = page_text(&port, &tab).await;
    port.shutdown().await;
    assert!(text.contains("replaced"), "{text}");
}

/// Controls that move in every way: into place, for ever, in place, slowly, for a moment, and in a box that a script moves on and on.
const MOVING: &str = r#"<!doctype html><body style="margin:0;height:4000px"><style>
@keyframes slide { from { transform: translateX(-8000px) } }
@keyframes jump { to { transform: translateX(900px) } }
@keyframes pulse { to { transform: scale(1.4) } } @keyframes rise { to { transform: translateY(40px) } }
@keyframes push { to { transform: translateX(900px) } }
@keyframes toast { 0%, 100% { transform: translateX(-3000px) } 10%, 90% { transform: none } }
button, a { position: absolute; left: 300px } #drawer.open { animation: slide 1s linear } #drawer button { width: 10px; padding: 0 }
#jumps { top: 100px; left: 0; animation: jump 150ms linear infinite alternate }
#pulses { top: 200px; animation: pulse 300ms infinite alternate } #flat { top: 300px; width: 90px; animation: rise 20s }
.open ~ #toasts { top: 400px; animation: toast 6s } #pushed.open { animation: push 600ms cubic-bezier(.4,0,.2,1) both } #p4 { animation: pulse 300ms infinite alternate } #pushed button { width: 24px; padding: 0 } #streams { top: 0; left: 600px; width: 200px; transition: height .3s }
</style>
<p id="end"></p><div id="drawer"></div><div id="pushed"></div><button id="jumps">Jumps</button><button id="pulses">Pulses</button><button id="toasts">Undo</button><button id="meters" style="top:600px">Stop</button>
<a id="flat"><i style="position:absolute;width:90px;height:40px;background:#ccc"></i></a>
<form><input name="parentElement" hidden><input name="getRootNode" hidden></form>
<div id="streams" style="position:absolute;height:60px"><button type="button" id="stops" style="left:0">Stop</button></div><p id="out" style="position:fixed;top:0">log:</p><script>
for (let i = 0; i < 60; i++) drawer.innerHTML += '<button id="d' + i + '" style="left:' + i * 10 + 'px">.</button>';
for (let i = 0; i < 9; i++) pushed.innerHTML += '<button id="p' + i + '" style="top:500px;left:' + i * 24 + 'px">.</button>';
onclick = (e) => { out.textContent += ' ' + (e.target.closest('[id]')?.id || 'page'); };
let height = 60; const stream = () => { streams.style.height = (height += 0.2) + 'px'; requestAnimationFrame(stream); }; stream();
const meter = () => { meters.animate({ scale: [1, 1.01] }, { duration: 100, fill: 'forwards' }); requestAnimationFrame(meter); }; meter();
const steps = [['0 -240px', '.25s ease-out'], ['0 -235px', '.08s'], ['0 -240px', '.08s']];
const step = () => { const next = steps.shift(); if (!next) return void (end.textContent = 'settled'); pushed.style.transition = 'translate ' + next[1]; pushed.style.translate = next[0]; };
pushed.onanimationend = () => requestAnimationFrame(step); pushed.ontransitionend = step;
</script></body>"#;

#[tokio::test]
async fn a_moving_target_is_clicked_where_it_stops_or_not_at_all() {
    let Some(port) = port_or_skip() else { return };
    let (_server, tab) = open_page(&port, MOVING).await;
    let run = |js: &str| run_op(&port, &tab, json!({"op": "evaluate", "expression": js}));
    ok_parts(run("drawer.className = 'open'").await);
    ok_parts(run_op(&port, &tab, click_on("#d30")).await);
    ok_parts(run("pushed.className = 'open'").await);
    ok_parts(run_op(&port, &tab, click_on("#p4")).await);
    let started = Instant::now();
    for slow_enough in ["#toasts", "#pulses", "#flat", "#stops", "#meters"] {
        assert_outcomes(&port, &tab, [(click_on(slow_enough), "ok")]).await;
    }
    let took = started.elapsed();
    assert!(took.as_millis() < 2500, "{took:?}");
    assert_refusal(&port, &tab, click_on("#jumps"), "field_mismatch").await;
    let text = page_text(&port, &tab).await;
    let log = "log: d30 p4 toasts pulses flat stops meters\"";
    assert!(text.contains("settled") && text.contains(log), "{text}");
    ok_parts(run("void (out.animate([], 700).onfinish = () => alert('Hi'))").await);
    assert_refusal(&port, &tab, click_on("#jumps"), "dialog_open").await;
    port.shutdown().await;
}

/// Rows in a list, the first under a layer. The page behind ?next has no layer.
const COVERED_ROWS: &str = r#"<!doctype html><body><div id="list"><div><b>Log 12:04:40</b> <button id="ann"><svg width="40" height="20"><title>Drop</title></svg></button><span id="host">Save</span><label><input id="box" type="checkbox"><i id="knob" role="img" style="display:inline-block;width:30px;height:20px"></i></label><img id="pic" src="/a.png"></div><div><b>Log 12:04:39</b> <button>Drop</button></div></div>
<form><input name="parentNode" hidden><input name="getAttribute" hidden><input name="nodeType" hidden></form><p id="tick">9:00:01</p><p id="out">log:</p><div id="cover" style="position:fixed;inset:0;background:#ccc"></div><script>if (location.search) cover.remove();
onclick = (e) => { out.textContent += ' ' + e.target.closest('div').firstChild.textContent; };
host.attachShadow({ mode: 'open' }).innerHTML = '<u>Lee</u><button><slot></slot></button>';
const fill = (...names) => names.forEach((name, i) => { if (!list.children[i]) list.append(list.children[0].cloneNode(true)); list.children[i].querySelector('b').textContent = name; });
const then = (change) => { out.animate([], 700).onfinish = change; };
const slide = (ms = 1500) => { cover.remove(); list.animate([{ translate: '-9000px' }, {}], ms); };
// The layer leaves once the page was scrolled to the button, which then slides in for longer than one try waits.
const lower = () => { list.style.marginTop = '3000px'; cover.style.pointerEvents = 'none';
  const lid = list.appendChild(cover); lid.style = 'position:absolute;width:100%;height:60px;margin-top:-60px;background:#ccc';
  onscroll = () => { onscroll = null; then(() => slide(4500)); }; };
</script></body>"#;

/// A click with a timeout waits for a layer to leave and for its target to slide in. One by ref goes only to a page
/// that still says the same after the slide, while the words of what a selector names may change.
#[tokio::test]
async fn a_waiting_click_reaches_its_target_and_by_ref_no_other_content_or_document() {
    let Some(port) = port_or_skip() else { return };
    let role = |name: &str| selector(&format!(r#"role=button[name="{name}"] >> nth=0"#));
    let renamed = "slide(); then(() => fill('Log 12:04:41', 'Log 12:04:40', 'Log 12:04:39'))";
    let inside = "slide(); then(() => { host.shadowRoot.firstChild.textContent = 'Kim' })";
    let added = "then(() => { slide(); then(() => { list.append('More', list.firstChild); tick.textContent = '9:00:02'; const s = document.createElement('style'); document.body.append(s); s.append('b {}'); s.remove(); }) })";
    let kept = "slide(); then(() => { ann.querySelector('title').textContent = 'Keep' })";
    let loads = "slide(); then(() => { host.firstChild.data = 'Load' })";
    let checks = "slide(); then(() => { box.checked = true })";
    let redrawn = "slide(); then(() => { pic.outerHTML = '<img src=/b.png>' })";
    let next = "then(() => { location.search = 'next' })";
    for (change, target, expected, log) in [
        ("0", selector("#ann"), "occluded", "log:\""),
        ("lower()", selector("#ann"), "ok", "log: Log 12:04:40"),
        (added, Value::Null, "ok", "log: Log 12:04:40"),
        (renamed, Value::Null, "stale_reference", "log:\""),
        (renamed, selector("#ann"), "ok", "log: Log 12:04:41"),
        (inside, Value::Null, "stale_reference", "log:\""),
        (renamed, role("Drop"), "ok", "log: Log 12:04:41"),
        (kept, role("Drop"), "stale_reference", "log:\""),
        (loads, role("Save"), "stale_reference", "log:\""),
        (checks, selector("#box"), "ok", "log:\""),
        (checks, selector("#knob"), "stale_reference", "log:\""),
        (redrawn, Value::Null, "stale_reference", "log:\""),
        (next, Value::Null, "stale_reference", "log:\""),
    ] {
        let (_server, tab) = open_page(&port, COVERED_ROWS).await;
        let target = match target {
            Value::Null => ref_to(&port, &tab, "Drop").await,
            named => named,
        };
        let later = json!({"op": "evaluate", "expression": format!("void ({{ go() {{ {change} }} }}).go()")});
        ok_parts(run_op(&port, &tab, later).await);
        let wait = if change == "0" { 600 } else { 9000 };
        let mut click = json!({"op": "click", "target": target, "timeoutMs": wait});
        if change == checks && expected == "ok" {
            click["checked"] = json!(true);
        }
        assert_outcomes(&port, &tab, [(click, expected)]).await;
        assert!(read_until(&port, &tab, log).await, "{change}");
        ok_parts(run_op(&port, &tab, json!({"op": "close"})).await);
    }
    port.shutdown().await;
}

/// A frame of another site that is out of view draws nothing, so an animation in it begins only after the scroll.
#[tokio::test]
async fn a_click_reaches_a_frame_whose_animation_has_not_begun() {
    let Some(port) = port_or_skip() else { return };
    let holder = r#"<body style="height:9000px"><iframe src="__CROSS__/frame" style="margin-top:4000px"></iframe></body>"#;
    let inside = r#"<style>@keyframes in { 1%, to { translate: 45% } }</style><button style="width:200px;animation:in 1s infinite" onclick="textContent='Paid'">Pay</button>"#;
    let (_servers, address) = framed(Some("localhost"), holder, inside).await;
    let tab = open(&port, &address).await;
    let target = ref_to(&port, &tab, "Pay").await;
    let started = Instant::now();
    ok_parts(run_op(&port, &tab, json!({"op": "click", "target": target})).await);
    assert!(started.elapsed().as_millis() < 2500);
    ref_to(&port, &tab, "Paid").await;
    port.shutdown().await;
}

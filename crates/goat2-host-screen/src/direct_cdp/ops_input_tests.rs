use super::*;
use crate::direct_cdp::ops_keys::{key_def, modifier_mask};
use crate::direct_cdp::test_support::*;
use goat2_contracts::screen_relay::ScreenTabOutcome;
use std::sync::Arc;

#[test]
fn targets_parse_like_the_helper() {
    assert_eq!(
        parse_target(Some(
            &json!({"kind": "ref", "elementRef": {"backendNodeId": 7}})
        )),
        Some(Target::Ref(7))
    );
    assert_eq!(
        parse_target(Some(
            &json!({"kind": "ref", "elementRef": {"backendNodeId": 0}})
        )),
        None
    );
    assert_eq!(
        parse_target(Some(&json!({"kind": "point", "point": {"x": 1.5, "y": 2}}))),
        Some(Target::Point(1.5, 2.0))
    );
    assert_eq!(
        parse_target(Some(&json!({"kind": "selector", "selector": ""}))),
        None
    );
    assert_eq!(parse_target(Some(&json!({"kind": "nope"}))), None);
    assert_eq!(
        parse_role_selector(r#"role=button[name="Go \"now\""]"#),
        Some(("button".to_owned(), Some("Go \"now\"".to_owned())))
    );
    assert_eq!(
        parse_role_selector("role=Link"),
        Some(("link".to_owned(), None))
    );
    assert_eq!(parse_role_selector("button.primary"), None);
    assert_eq!(parse_role_selector("role=a b"), None);

    // B5 unified role selector: substring default, exact (`s`/`exact`), RegExp, and NFC normalization.
    let (r1, m1) = parse_role_selector_spec(r#"role=button[name="submit order"]"#).unwrap();
    assert_eq!(r1, "button");
    assert!(matches_role_name(
        m1.as_ref().unwrap(),
        None,
        "Submit Order #42"
    ));

    let (_, m_exact) = parse_role_selector_spec(r#"role=button[name="Submit Order" s]"#).unwrap();
    assert!(!matches_role_name(
        m_exact.as_ref().unwrap(),
        None,
        "Submit Order #42"
    ));
    assert!(matches_role_name(
        m_exact.as_ref().unwrap(),
        None,
        "Submit   Order"
    ));

    let (_, m_re) = parse_role_selector_spec(r#"role=button[name=/order #\d+$/i]"#).unwrap();
    let RoleNameMatcher::Regex { source, flags } = m_re.as_ref().unwrap() else {
        panic!("expected regex matcher");
    };
    let compiled = compile_role_regex(source, flags).unwrap();
    assert!(matches_role_name(
        m_re.as_ref().unwrap(),
        Some(&compiled),
        "Submit Order #42"
    ));
    assert!(!matches_role_name(
        m_re.as_ref().unwrap(),
        Some(&compiled),
        "Cancel"
    ));

    let nfd_korean: String = "한글 저장".nfd().collect();
    let (_, m_ko) =
        parse_role_selector_spec(&format!("role=button[name={}]", json!(nfd_korean))).unwrap();
    assert!(matches_role_name(m_ko.as_ref().unwrap(), None, "한글 저장"));

    // ops_wait::evaluate_condition supports RegExp role selectors too.
    let cond = crate::direct_cdp::ops_wait::Condition {
        target: Some(Target::Selector(
            r#"role=button[name=/order #\d+$/i]"#.into(),
        )),
        ..Default::default()
    };
    let obs = json!({
        "title": "Shop",
        "elements": [{"backendNodeId": 5, "role": "button", "name": "Submit Order #42"}]
    });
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
    assert_eq!(
        (enter.code.as_str(), enter.key_code, enter.text.as_deref()),
        ("Enter", 13, Some("\r"))
    );
    let a = key_def("a").unwrap();
    assert_eq!((a.code.as_str(), a.key_code), ("KeyA", 65));
    assert_eq!(key_def("F5").unwrap().key_code, 116);
    assert_eq!(key_def("?").unwrap().code, "Slash");
    assert!(key_def("NotAKey").is_none());
    assert!(key_def("F13").is_none());
    assert_eq!(modifier_mask(&["ctrl".to_owned(), "shift".to_owned()]), 10);
    assert_eq!(
        parse_modifiers(Some(&json!(["alt", "meta"]))),
        Some(vec!["alt".to_owned(), "meta".to_owned()])
    );
    assert_eq!(parse_modifiers(Some(&json!(["hyper"]))), None);
}

const PAGE: &str = r#"<html><body style="margin:0">
<button id="b" style="position:absolute;left:10px;top:10px;width:120px;height:40px"
  onclick="document.getElementById('out').textContent='clicked'+event.detail">Press me</button>
<p id="out" style="position:absolute;left:10px;top:60px">none</p>
<input id="name" aria-label="Name" style="position:absolute;left:10px;top:100px"
  oninput="document.getElementById('mirror').textContent='typed:'+this.value">
<p id="mirror" style="position:absolute;left:10px;top:130px">-</p>
<select id="pick" aria-label="Pick" style="position:absolute;left:10px;top:170px"
  onchange="document.getElementById('picked').textContent='picked:'+this.value">
  <option value="a">Alpha</option><option value="b">Beta</option></select>
<p id="picked" style="position:absolute;left:10px;top:200px">-</p>
<p id="keys" style="position:absolute;left:10px;top:240px">-</p>
<div id="pad" style="position:absolute;left:300px;top:10px;width:200px;height:200px;background:#eee"></div>
<p id="drag" style="position:absolute;left:300px;top:220px">-</p>
<div style="position:absolute;top:0;height:4000px;width:1px"></div>
<script>
document.addEventListener('keydown', e => { document.getElementById('keys').textContent = 'key:' + e.key + (e.ctrlKey ? '+ctrl' : ''); });
let moves = 0, down = false;
const pad = document.getElementById('pad');
pad.addEventListener('mousedown', () => { down = true; moves = 0; });
document.addEventListener('mousemove', () => { if (down) moves++; });
document.addEventListener('mouseup', () => { if (down) { down = false; document.getElementById('drag').textContent = 'dragged:' + moves; } });
window.addEventListener('scroll', () => { document.getElementById('keys').textContent = 'scrolled:' + Math.round(window.scrollY); });
</script></body></html>"#;

async fn page_text(port: &crate::direct_cdp::port::DirectCdpTabPort, tab: &Value) -> String {
    let (_, page) = ok_parts(send(port, json!({"op": "read_page", "tabRef": tab})).await);
    page.unwrap().to_string()
}

fn selector(s: &str) -> Value {
    json!({"kind": "selector", "selector": s})
}

#[tokio::test]
async fn input_ops_drive_a_real_page() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_| {
        ("text/html".to_owned(), Vec::new(), PAGE.to_owned())
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;

    let clicked = send(
        &port,
        json!({"op": "click", "tabRef": tab, "target": selector("#b"), "count": 2}),
    )
    .await;
    assert!(
        matches!(
            clicked,
            ScreenTabOutcome::Ok {
                receipt: Some(_),
                ..
            }
        ),
        "{clicked:?}"
    );
    assert!(page_text(&port, &tab).await.contains("clicked2"));

    // A role selector resolves through the observation.
    let by_role = send(&port, json!({"op": "click", "tabRef": tab, "target": selector(r#"role=button[name="Press me"]"#)})).await;
    assert!(
        matches!(by_role, ScreenTabOutcome::Ok { .. }),
        "{by_role:?}"
    );
    assert!(page_text(&port, &tab).await.contains("clicked1"));

    let typed = send(
        &port,
        json!({"op": "type_text", "tabRef": tab, "target": selector("#name"), "text": "hello"}),
    )
    .await;
    assert!(matches!(typed, ScreenTabOutcome::Ok { .. }), "{typed:?}");
    assert!(page_text(&port, &tab).await.contains("typed:hello"));

    let set = send(
        &port,
        json!({"op": "set_value", "tabRef": tab, "target": selector("#name"), "text": "replaced"}),
    )
    .await;
    assert!(matches!(set, ScreenTabOutcome::Ok { .. }), "{set:?}");
    assert!(page_text(&port, &tab).await.contains("typed:replaced"));

    let picked = send(
        &port,
        json!({"op": "select", "tabRef": tab, "target": selector("#pick"), "label": "Beta"}),
    )
    .await;
    assert!(matches!(picked, ScreenTabOutcome::Ok { .. }), "{picked:?}");
    assert!(page_text(&port, &tab).await.contains("picked:b"));

    let key = send(
        &port,
        json!({"op": "press_key", "tabRef": tab, "key": "k", "modifiers": ["ctrl"]}),
    )
    .await;
    assert!(matches!(key, ScreenTabOutcome::Ok { .. }), "{key:?}");
    assert!(page_text(&port, &tab).await.contains("key:k+ctrl"));

    let dragged = send(
        &port,
        json!({
            "op": "drag", "tabRef": tab,
            "from": {"kind": "point", "point": {"x": 320, "y": 30}},
            "to": {"kind": "point", "point": {"x": 480, "y": 180}},
            "steps": 5,
        }),
    )
    .await;
    assert!(
        matches!(dragged, ScreenTabOutcome::Ok { .. }),
        "{dragged:?}"
    );
    assert!(page_text(&port, &tab).await.contains("dragged:5"));

    let scrolled = send(&port, json!({"op": "scroll", "tabRef": tab, "deltaY": 600})).await;
    assert!(
        matches!(scrolled, ScreenTabOutcome::Ok { .. }),
        "{scrolled:?}"
    );
    assert!(read_until(&port, &tab, "scrolled:").await);

    // Refusals happen before any effect.
    assert_eq!(
        refusal(
            send(
                &port,
                json!({"op": "click", "tabRef": tab, "target": selector("#missing")})
            )
            .await
        ),
        "field_mismatch"
    );
    assert_eq!(
        refusal(
            send(
                &port,
                json!({"op": "click", "tabRef": tab, "target": selector("#b"), "count": 4})
            )
            .await
        ),
        "params_not_allowed"
    );
    assert_eq!(
        refusal(
            send(
                &port,
                json!({"op": "press_key", "tabRef": tab, "key": "NotAKey"})
            )
            .await
        ),
        "params_not_allowed"
    );
    assert_eq!(
        refusal(
            send(
                &port,
                json!({"op": "select", "tabRef": tab, "target": selector("#pick")})
            )
            .await
        ),
        "params_not_allowed"
    );
    port.shutdown().await;
}

#[test]
fn b6_screenshot_point_target_parsing() {
    assert_eq!(
        parse_target(Some(&json!({
            "kind": "point",
            "point": {"x": 400, "y": 300, "coordinateSpace": "screenshot"}
        }))),
        Some(Target::ScreenshotPoint(400.0, 300.0))
    );
    assert_eq!(
        parse_target(Some(&json!({
            "kind": "point",
            "point": {"x": 400, "y": 300, "observationId": "obs-1", "regionId": "reg-1"}
        }))),
        Some(Target::ScreenshotPoint(400.0, 300.0))
    );
    assert_eq!(
        parse_target(Some(&json!({
            "kind": "point",
            "point": {"x": 400, "y": 300, "coordinateSpace": "css"}
        }))),
        Some(Target::Point(400.0, 300.0))
    );
}

const B6_PAGE: &str = r#"<html><body style="margin:0">
<div id="rich" contenteditable="true" aria-label="Rich Editor"
  style="position:absolute;left:10px;top:10px;width:260px;height:80px;border:1px solid #888">old</div>
<p id="rich-log" style="position:absolute;left:10px;top:100px">-</p>

<button id="upload-trigger" style="position:absolute;left:10px;top:140px;width:140px;height:36px">Upload via Button</button>
<input id="hidden-file" type="file" style="display:none">
<p id="upload-out" style="position:absolute;left:10px;top:185px">files:none</p>

<select id="sel-disabled" disabled style="position:absolute;left:10px;top:220px">
  <option value="a">A</option>
</select>
<select id="sel-opts" multiple style="position:absolute;left:120px;top:220px">
  <option value="x">X</option>
  <option value="y" disabled>Y</option>
  <optgroup label="Disabled Group" disabled><option value="g">G</option></optgroup>
  <option value="z">Z</option>
</select>
<p id="sel-out" style="position:absolute;left:10px;top:290px">-</p>

<canvas id="board" width="200" height="100"
  style="position:absolute;left:320px;top:10px;width:200px;height:100px;background:#eef"></canvas>
<p id="canvas-out" style="position:absolute;left:320px;top:120px">canvas:none</p>

<div id="lit-host" style="position:absolute;left:320px;top:160px;width:260px;height:80px">
  Bare Slotted Text
  <span>Slotted Light Text</span>
</div>
<div id="closed-btn-host" style="position:absolute;left:320px;top:250px;width:120px;height:36px"></div>

<script>
const rich = document.getElementById('rich');
const richKeys = [];
rich.addEventListener('keydown', (e) => {
  if (e.key === 'Enter' || e.key === 'Tab') {
    richKeys.push(e.key);
    if (e.key === 'Tab') { e.preventDefault(); document.execCommand('insertText', false, '\t'); }
  }
  document.getElementById('rich-log').textContent = 'keys:' + richKeys.join(',') + '|text:' + JSON.stringify(rich.innerText);
});
rich.addEventListener('input', () => {
  document.getElementById('rich-log').textContent = 'keys:' + richKeys.join(',') + '|text:' + JSON.stringify(rich.innerText);
});

const hiddenFile = document.getElementById('hidden-file');
document.getElementById('upload-trigger').addEventListener('click', () => hiddenFile.click());
hiddenFile.addEventListener('change', () => {
  const names = Array.from(hiddenFile.files || []).map((f) => f.name).join(',');
  document.getElementById('upload-out').textContent = 'files:' + names;
});

const selOpts = document.getElementById('sel-opts');
selOpts.addEventListener('change', () => {
  const vals = Array.from(selOpts.selectedOptions).map((o) => o.value).join(',');
  document.getElementById('sel-out').textContent = 'multi:' + vals;
});

const board = document.getElementById('board');
board.addEventListener('click', (e) => {
  document.getElementById('canvas-out').textContent = 'canvas:' + Math.round(e.clientX) + ',' + Math.round(e.clientY);
});

// Nested open shadow DOM with <slot> + fallback slot (Lit pattern)
const host = document.getElementById('lit-host');
const outer = host.attachShadow({ mode: 'open' });
outer.innerHTML = '<div id="inner-host"><slot></slot></div><slot name="empty">Fallback Slot Text</slot><slot hidden>Hidden Slot Text</slot>';
const inner = outer.getElementById('inner-host').attachShadow({ mode: 'open' });
inner.innerHTML = '<h3>Nested Shadow Heading</h3><slot></slot>';

// Closed shadow non-editable button (verifies set_value refuses without clicking)
const cHost = document.getElementById('closed-btn-host');
const cRoot = cHost.attachShadow({ mode: 'closed' });
cRoot.innerHTML = '<button id="cbtn" aria-label="Closed Only Btn" style="width:100px;height:32px">Closed Only Btn</button>';
</script></body></html>"#;

#[tokio::test]
async fn b6_rich_editor_file_chooser_canvas_dpr_and_lit_shadow_dom() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_| {
        ("text/html".to_owned(), Vec::new(), B6_PAGE.to_owned())
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;

    // 1. Lit nested Shadow DOM + <slot> + fallback + <canvas> role in observe() and read_page().
    let (_, obs_val) = ok_parts(send(&port, json!({"op": "observe", "tabRef": tab})).await);
    let obs = obs_val.unwrap();
    let els = obs["elements"].as_array().unwrap();
    assert!(
        els.iter().any(|e| e["role"] == "canvas"),
        "expected canvas role in observe: {els:?}"
    );
    let read = page_text(&port, &tab).await;
    assert!(read.contains("Nested Shadow Heading"), "{read}");
    assert!(read.contains("Slotted Light Text"), "{read}");
    assert!(read.contains("Bare Slotted Text"), "{read}");
    assert!(read.contains("Fallback Slot Text"), "{read}");
    assert!(!read.contains("Hidden Slot Text"), "{read}");

    // Bare slotted text node has bounds and clicking it does not crash center_by_id.js or latch unknown_effect.
    let slotted_text_el = els
        .iter()
        .find(|e| e["text"].as_str() == Some("Bare Slotted Text"))
        .expect("bare slotted text element");
    assert!(slotted_text_el.get("bounds").is_some(), "{slotted_text_el}");
    let slotted_click = send(
        &port,
        json!({"op": "click", "tabRef": tab, "target": {"kind": "ref", "elementRef": {"backendNodeId": slotted_text_el["backendNodeId"]}}}),
    )
    .await;
    assert!(
        matches!(slotted_click, ScreenTabOutcome::Ok { .. }),
        "{slotted_click:?}"
    );

    // Closed-shadow non-editable button refuses set_value with field_mismatch without mutating.
    let closed_btn = els
        .iter()
        .find(|e| {
            e["name"].as_str() == Some("Closed Only Btn")
                || e["text"].as_str() == Some("Closed Only Btn")
        })
        .expect("closed shadow button");
    let bad_closed_set = send(
        &port,
        json!({"op": "set_value", "tabRef": tab, "target": {"kind": "ref", "elementRef": {"backendNodeId": closed_btn["backendNodeId"]}}, "text": "nope"}),
    )
    .await;
    assert_eq!(refusal(bad_closed_set), "field_mismatch");

    // 2. ContentEditable rich editor: set_value clears "old" and replaces via real Enter/Tab + NFC Korean.
    let nfd_korean: String = "한글".nfd().collect();
    let rich_text = format!("alpha\n\t{nfd_korean}");
    let set_res = send(
        &port,
        json!({"op": "set_value", "tabRef": tab, "target": selector("#rich"), "text": rich_text}),
    )
    .await;
    assert!(
        matches!(set_res, ScreenTabOutcome::Ok { .. }),
        "{set_res:?}"
    );
    let after_rich = page_text(&port, &tab).await;
    assert!(after_rich.contains("keys:Enter,Tab"), "{after_rich}");
    assert!(after_rich.contains("한글"), "{after_rich}");
    assert!(
        !after_rich.contains("old"),
        "expected old text cleared: {after_rich}"
    );

    // 3. Page.fileChooserOpened deterministic button upload + post-click single-file mismatch settles as unknown/lost_channel.
    let tmp = tempfile::tempdir().unwrap();
    let f1 = tmp.path().join("report.txt");
    let f2 = tmp.path().join("extra.txt");
    std::fs::write(&f1, b"hello").unwrap();
    std::fs::write(&f2, b"world").unwrap();
    let roots = vec![tmp.path().to_path_buf()];

    let multi_after_click = match port
        .send(
            &thread(),
            request(json!({
                "op": "upload",
                "tabRef": tab,
                "target": selector("#upload-trigger"),
                "files": [f1.to_string_lossy(), f2.to_string_lossy()],
            })),
            soon(),
            &roots,
        )
        .await
    {
        crate::screen::relay::TabSend::Answered(o) => o,
        other => panic!("not answered: {other:?}"),
    };
    assert!(
        matches!(multi_after_click, ScreenTabOutcome::Unknown { .. }),
        "post-click multi-file mismatch must settle unknown, got {multi_after_click:?}"
    );
    let _ = ok_parts(send(&port, json!({"op": "observe", "tabRef": tab})).await);

    let single_ok = match port
        .send(
            &thread(),
            request(json!({
                "op": "upload",
                "tabRef": tab,
                "target": selector("#upload-trigger"),
                "files": [f1.to_string_lossy()],
            })),
            soon(),
            &roots,
        )
        .await
    {
        crate::screen::relay::TabSend::Answered(o) => o,
        other => panic!("not answered: {other:?}"),
    };
    assert!(
        matches!(single_ok, ScreenTabOutcome::Ok { .. }),
        "{single_ok:?}"
    );
    assert!(read_until(&port, &tab, "files:report.txt").await);

    // 4. Disabled <select> / <option> / <optgroup> refused; multi-select `values` succeeds.
    assert_eq!(
        refusal(
            send(
                &port,
                json!({"op": "select", "tabRef": tab, "target": selector("#sel-disabled"), "value": "a"})
            )
            .await
        ),
        "field_mismatch"
    );
    assert_eq!(
        refusal(
            send(
                &port,
                json!({"op": "select", "tabRef": tab, "target": selector("#sel-opts"), "value": "y"})
            )
            .await
        ),
        "field_mismatch"
    );
    assert_eq!(
        refusal(
            send(
                &port,
                json!({"op": "select", "tabRef": tab, "target": selector("#sel-opts"), "value": "g"})
            )
            .await
        ),
        "field_mismatch"
    );
    let multi_sel = send(
        &port,
        json!({"op": "select", "tabRef": tab, "target": selector("#sel-opts"), "values": ["x", "z"]}),
    )
    .await;
    assert!(
        matches!(multi_sel, ScreenTabOutcome::Ok { .. }),
        "{multi_sel:?}"
    );
    assert!(page_text(&port, &tab).await.contains("multi:x,z"));

    // 5. Screenshot returns DPR/scale metadata (scale = pixelWidth / cssWidth) and screenshot-space click maps onto canvas.
    let (_, shot_val) = ok_parts(send(&port, json!({"op": "screenshot", "tabRef": tab})).await);
    let shot = shot_val.unwrap();
    let pw = shot["pixelWidth"].as_u64().unwrap_or(0);
    let cw = shot["cssWidth"].as_f64().unwrap_or(0.0);
    assert!(pw > 0 && cw > 0.0, "{shot}");
    assert!(shot["dpr"].as_f64().unwrap_or(0.0) > 0.0, "{shot}");
    assert!(
        shot["pageScaleFactor"].as_f64().unwrap_or(0.0) > 0.0,
        "{shot}"
    );
    let scale = shot["scale"].as_f64().unwrap_or(1.0);
    assert!(
        (scale - (pw as f64 / cw)).abs() < 0.01,
        "scale={scale}, pw={pw}, cw={cw}"
    );
    // Canvas sits at CSS (320..520, 10..110); click CSS (420, 60) via screenshot pixels (420 * scale, 60 * scale).
    let click_canvas = send(
        &port,
        json!({
            "op": "click",
            "tabRef": tab,
            "target": {
                "kind": "point",
                "point": {
                    "x": (420.0 * scale).round() as i32,
                    "y": (60.0 * scale).round() as i32,
                    "coordinateSpace": "screenshot"
                }
            }
        }),
    )
    .await;
    assert!(
        matches!(click_canvas, ScreenTabOutcome::Ok { .. }),
        "{click_canvas:?}"
    );
    assert!(page_text(&port, &tab).await.contains("canvas:420,60"));

    port.shutdown().await;
}

#[tokio::test]
async fn b7_direct_cdp_observe_filters_read_page_options_click_checked_timeout_and_dialog_seq() {
    let Some(port) = port_or_skip() else { return };
    let html = r#"<!doctype html><title>B7</title><body style="margin:0">
      <div id="outside">
        <p id="p-out">Outside paragraph</p>
        <button id="btn-out">OutBtn</button>
      </div>
      <div id="panel">
        <h2 id="h-in">Panel Heading</h2>
        <p id="p-in">Panel paragraph text alpha beta gamma.</p>
        <a id="lnk-in" href="https://example.org/docs">Docs Link</a>
        <button id="btn-in">InBtn</button>
        <input id="chk" type="checkbox">
        <input id="chk-dis" type="checkbox" disabled>
        <button id="btn-dialog">TriggerDialog</button>
      </div>
      <div style="height:2400px"></div>
      <button id="btn-far">FarBelow</button>
      <div id="log"></div>
      <script>
        var clicks = 0;
        document.getElementById('chk').addEventListener('click', function() {
          clicks += 1;
          document.getElementById('log').textContent = 'chk:' + this.checked + ':clicks:' + clicks;
        });
        document.getElementById('btn-dialog').addEventListener('click', function() {
          // discipline-allow: test-fixed-sleep open modal dialog asynchronously after click handler returns
          setTimeout(function() {
            var r1 = confirm('Step 1?');
            var r2 = prompt('Step 2?', 'def');
            document.getElementById('log').textContent = 'dlg:' + r1 + ':' + r2;
          }, 10);
        });
        // discipline-allow: test-fixed-sleep intentionally delay element mount to verify click timeoutMs polling
        setTimeout(function() {
          var b = document.createElement('button');
          b.id = 'btn-delayed';
          b.textContent = 'LateBtn';
          b.addEventListener('click', function() {
            document.getElementById('log').textContent = 'delayed:clicked';
          });
          document.getElementById('panel').appendChild(b);
        }, 250);
      </script>
    </body>"#;
    let server = Server::start(Arc::new(move |_| {
        ("text/html".to_owned(), Vec::new(), html.to_owned())
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;

    // 1. observe({ interactiveOnly, fullPage: false, scope }) + unmatched scope refusal.
    let (_, obs_interactive) = ok_parts(
        send(
            &port,
            json!({"op": "observe", "tabRef": tab, "interactiveOnly": true}),
        )
        .await,
    );
    let interactive_els = obs_interactive.unwrap()["elements"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        interactive_els
            .iter()
            .all(|e| e["role"].as_str() != Some("text") && e["role"].as_str() != Some("heading")),
        "interactiveOnly must exclude non-interactive text/heading: {interactive_els:?}"
    );
    assert!(
        interactive_els
            .iter()
            .any(|e| e["name"].as_str() == Some("InBtn"))
    );

    let (_, obs_viewport) = ok_parts(
        send(
            &port,
            json!({"op": "observe", "tabRef": tab, "fullPage": false}),
        )
        .await,
    );
    let viewport_els = obs_viewport.unwrap()["elements"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        !viewport_els
            .iter()
            .any(|e| e["name"].as_str() == Some("FarBelow")),
        "fullPage:false must omit offscreen FarBelow: {viewport_els:?}"
    );

    let (_, obs_scoped) = ok_parts(
        send(
            &port,
            json!({"op": "observe", "tabRef": tab, "scope": "#panel"}),
        )
        .await,
    );
    let scoped_els = obs_scoped.unwrap()["elements"].as_array().unwrap().clone();
    assert!(
        scoped_els
            .iter()
            .any(|e| e["name"].as_str() == Some("InBtn")),
        "scope #panel must include InBtn: {scoped_els:?}"
    );
    assert!(
        !scoped_els
            .iter()
            .any(|e| e["name"].as_str() == Some("OutBtn")),
        "scope #panel must exclude OutBtn: {scoped_els:?}"
    );
    assert_eq!(
        refusal(
            send(
                &port,
                json!({"op": "observe", "tabRef": tab, "scope": "#no-such-panel"})
            )
            .await
        ),
        "field_mismatch"
    );

    // 2. read_page({ format: "markdown" | "text", offset, maxChars, scope }) + invalid format refusal.
    let (_, md_val) = ok_parts(
        send(
            &port,
            json!({"op": "read_page", "tabRef": tab, "format": "markdown", "scope": "#panel"}),
        )
        .await,
    );
    let md_text = md_val.unwrap()["text"].as_str().unwrap().to_owned();
    assert!(md_text.contains("## Panel Heading"), "{md_text}");
    assert!(
        md_text.contains("[Docs Link](https://example.org/docs)"),
        "{md_text}"
    );
    assert!(!md_text.contains("Outside paragraph"), "{md_text}");

    let (_, txt_val) = ok_parts(
        send(
            &port,
            json!({"op": "read_page", "tabRef": tab, "format": "text", "scope": "#panel", "maxChars": 20}),
        )
        .await,
    );
    let txt_page = txt_val.unwrap();
    assert_eq!(txt_page["format"], "text");
    assert_eq!(txt_page["hasMore"], true);
    assert_eq!(txt_page["nextOffset"], 20);
    assert!(!txt_page["text"].as_str().unwrap().contains("## "));

    let (_, page2_val) = ok_parts(
        send(
            &port,
            json!({"op": "read_page", "tabRef": tab, "format": "text", "scope": "#panel", "offset": 20, "maxChars": 30}),
        )
        .await,
    );
    let page2 = page2_val.unwrap();
    assert_eq!(page2["offset"], 20);
    assert!(!page2["text"].as_str().unwrap().is_empty());

    assert!(
        serde_json::from_value::<goat2_contracts::screen_relay::ScreenTabRequest>(
            json!({"op": "read_page", "tabRef": tab, "format": "html"})
        )
        .is_err(),
        "wire contract must reject unsupported read_page format"
    );

    // 3. click({ timeoutMs }) waits for delayed button and clicks it.
    let delayed = send(
        &port,
        json!({"op": "click", "tabRef": tab, "target": selector("#btn-delayed"), "timeoutMs": 3000}),
    )
    .await;
    assert!(
        matches!(delayed, ScreenTabOutcome::Ok { .. }),
        "{delayed:?}"
    );
    assert!(page_text(&port, &tab).await.contains("delayed:clicked"));

    // 4. click({ checked }) toggles when different, skips when already matching, refuses non-checkable / disabled.
    let chk_on = send(
        &port,
        json!({"op": "click", "tabRef": tab, "target": selector("#chk"), "checked": true}),
    )
    .await;
    assert!(matches!(chk_on, ScreenTabOutcome::Ok { .. }), "{chk_on:?}");
    assert!(page_text(&port, &tab).await.contains("chk:true:clicks:1"));

    // Second click({ checked: true }) skips clicking so click count stays 1!
    let chk_noop = send(
        &port,
        json!({"op": "click", "tabRef": tab, "target": selector("#chk"), "checked": true}),
    )
    .await;
    assert!(
        matches!(chk_noop, ScreenTabOutcome::Ok { .. }),
        "{chk_noop:?}"
    );
    assert!(page_text(&port, &tab).await.contains("chk:true:clicks:1"));

    // Refuses non-checkable button and disabled checkbox when state differs.
    assert_eq!(
        refusal(
            send(
                &port,
                json!({"op": "click", "tabRef": tab, "target": selector("#btn-in"), "checked": true})
            )
            .await
        ),
        "field_mismatch"
    );
    assert_eq!(
        refusal(
            send(
                &port,
                json!({"op": "click", "tabRef": tab, "target": selector("#chk-dis"), "checked": true})
            )
            .await
        ),
        "field_mismatch"
    );

    // 5. Monotonic dialog.seq across chained confirm -> prompt.
    let trigger = send(
        &port,
        json!({"op": "click", "tabRef": tab, "target": selector("#btn-dialog")}),
    )
    .await;
    assert!(
        matches!(trigger, ScreenTabOutcome::Ok { .. }),
        "{trigger:?}"
    );
    let mut seq1 = 0u64;
    for _ in 0..40 {
        let (_, obs) = ok_parts(send(&port, json!({"op": "observe", "tabRef": tab})).await);
        if let Some(d) = obs.as_ref().and_then(|v| v.get("dialog")) {
            assert_eq!(d["type"], "confirm");
            seq1 = d["seq"].as_u64().unwrap_or(0);
            break;
        }
        // discipline-allow: test-fixed-sleep bounded poll interval awaiting modal dialog event
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(seq1 >= 1, "expected dialog seq >= 1");
    let ans1 = send(
        &port,
        json!({"op": "dialog", "tabRef": tab, "accept": true}),
    )
    .await;
    assert!(matches!(ans1, ScreenTabOutcome::Ok { .. }), "{ans1:?}");

    let mut seq2 = 0u64;
    for _ in 0..40 {
        let (_, obs) = ok_parts(send(&port, json!({"op": "observe", "tabRef": tab})).await);
        if let Some(d) = obs.as_ref().and_then(|v| v.get("dialog"))
            && d["type"] == "prompt"
        {
            seq2 = d["seq"].as_u64().unwrap_or(0);
            break;
        }
        // discipline-allow: test-fixed-sleep bounded poll interval awaiting chained prompt dialog event
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(
        seq2 > seq1,
        "expected monotonic dialog seq: {seq2} > {seq1}"
    );
    let ans2 = send(
        &port,
        json!({"op": "dialog", "tabRef": tab, "accept": true, "promptText": "ok"}),
    )
    .await;
    assert!(matches!(ans2, ScreenTabOutcome::Ok { .. }), "{ans2:?}");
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

/// A styled checkbox or radio lies under its label's own drawing: the click lands on the label, which toggles it.
#[tokio::test]
async fn a_click_on_a_checkbox_or_radio_under_its_label_toggles_it() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(
        r#"<style>.row{position:relative;display:block;width:200px;height:40px;margin:10px}
        .row input{position:absolute;left:10px;top:10px;width:16px;height:16px;margin:0}
        .row .art{position:absolute;inset:0;background:#ccc}</style>
        <label class="row"><input type="checkbox" id="inside"><span class="art">Inside</span></label>
        <div class="row"><input type="radio" id="beside"><label class="art" for="beside">Beside</label></div>"#,
    ))
    .await;
    let tab = open(&port, &server.url("/")).await;
    for id in ["inside", "beside"] {
        let click = json!({"op": "click", "tabRef": tab, "checked": true, "timeoutMs": 2000,
            "target": {"kind": "selector", "selector": format!("#{id}")}});
        let clicked = send(&port, click).await;
        assert!(
            matches!(clicked, ScreenTabOutcome::Ok { .. }),
            "{id}: {clicked:?}"
        );
        let on = json!({"op": "wait_for", "tabRef": tab, "timeoutMs": 2000,
            "condition": {"target": {"kind": "selector", "selector": format!("#{id}")}, "checked": true}});
        assert_eq!(
            ok_parts(send(&port, on).await).1.unwrap()["met"],
            true,
            "{id}"
        );
    }
    port.shutdown().await;
}

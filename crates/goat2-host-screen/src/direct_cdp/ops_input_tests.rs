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
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(page_text(&port, &tab).await.contains("scrolled:"));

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

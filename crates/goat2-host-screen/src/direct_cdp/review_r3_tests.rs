//! Regression tests for review round 3: closed shadow roots in screenshots, and print-time or
//! generated content in PDFs.

use super::test_support::*;
use base64::Engine as _;
use goat2_contracts::screen_relay::ScreenTabOutcome;
use serde_json::json;
use std::sync::Arc;

async fn titled(
    port: &crate::direct_cdp::port::DirectCdpTabPort,
    tab: &serde_json::Value,
    title: &str,
) -> bool {
    eventually(|| async {
        matches!(send(port, json!({"op": "status", "tabRef": tab})).await,
            ScreenTabOutcome::Ok { value: Some(v), .. } if v.as_value()["title"] == title)
    })
    .await
}

#[tokio::test]
async fn screenshots_mask_closed_shadow_root_hosts() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_| {
        (
            "text/html".to_owned(),
            Vec::new(),
            r#"<html><body style="margin:0;background:#fff"><div id="host" style="position:absolute;left:30px;top:30px;width:320px;height:60px"></div>
<script>const r = document.getElementById('host').attachShadow({mode: 'closed'}); const i = document.createElement('input'); i.type = 'password'; i.value = 'Cl0sedRootPw'; i.style.cssText = 'width:300px;height:40px;border:0;background:#fff'; r.appendChild(i); document.title = 'built';</script></body></html>"#.to_owned(),
        )
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    assert!(titled(&port, &tab, "built").await);
    let (_, shot) = ok_parts(send(&port, json!({"op": "screenshot", "tabRef": tab})).await);
    let png = base64::engine::general_purpose::STANDARD
        .decode(shot.unwrap()["base64"].as_str().unwrap())
        .unwrap();
    let image = image::load_from_memory(&png).unwrap().to_rgba8();
    assert_eq!(image.get_pixel(150, 50).0, [128, 128, 128, 255]);
    assert_eq!(image.get_pixel(1000, 600).0, [255, 255, 255, 255]);
    port.shutdown().await;
}

#[tokio::test]
async fn pdf_refuses_secrets_in_generated_content_and_beforeprint_handlers_never_run() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|path: &str| {
        let body = match path {
            // Generated content that only exists under print media.
            "/css" => r#"<html><head><style>@media print { body::after { content: "card " "4111 1111 " "1111 1111"; } }</style></head><body><p>Report</p></body></html>"#,
            // A handler that would add a card number at print time.
            _ => r#"<html><body><p id="p">Report</p><script>addEventListener('beforeprint', () => { document.getElementById('p').textContent = 'card ' + ['4111', '1111', '1111', '1111'].join(' '); }); document.title = 'armed';</script></body></html>"#,
        };
        ("text/html".to_owned(), Vec::new(), body.to_owned())
    }))
    .await;
    let css = open(&port, &server.url("/css")).await;
    assert_eq!(
        refusal(send(&port, json!({"op": "pdf", "tabRef": css, "pdf": {}})).await),
        "redaction_refused"
    );
    let handler = open(&port, &server.url("/handler")).await;
    assert!(titled(&port, &handler, "armed").await);
    // Scripts are frozen through the print: the handler never runs, the page prints as checked.
    let (_, printed) =
        ok_parts(send(&port, json!({"op": "pdf", "tabRef": handler, "pdf": {}})).await);
    assert_eq!(printed.unwrap()["pages"], 1);
    let (_, page) = ok_parts(send(&port, json!({"op": "read_page", "tabRef": handler})).await);
    assert!(
        !page.unwrap().to_string().contains("4111"),
        "beforeprint handler ran"
    );
    port.shutdown().await;
}

#[tokio::test]
async fn screenshots_mask_closed_root_content_that_overflows_or_has_no_host_box() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_| {
        (
            "text/html".to_owned(),
            Vec::new(),
            r#"<html><body style="margin:0;background:#fff">
<div id="tiny" style="position:absolute;left:10px;top:10px;width:4px;height:4px;overflow:visible"></div>
<div id="contents" style="display:contents"></div>
<script>
const put = (host, left, top) => { const r = host.attachShadow({mode: 'closed'}); const i = document.createElement('input'); i.type = 'password'; i.value = 'Overfl0wSecret'; i.style.cssText = 'position:absolute;left:' + left + 'px;top:' + top + 'px;width:300px;height:40px;border:0;background:#fff'; r.appendChild(i); };
put(document.getElementById('tiny'), 400, 200);
put(document.getElementById('contents'), 30, 500);
document.title = 'built';
</script></body></html>"#.to_owned(),
        )
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    assert!(titled(&port, &tab, "built").await);
    let (_, shot) = ok_parts(send(&port, json!({"op": "screenshot", "tabRef": tab})).await);
    let png = base64::engine::general_purpose::STANDARD
        .decode(shot.unwrap()["base64"].as_str().unwrap())
        .unwrap();
    let image = image::load_from_memory(&png).unwrap().to_rgba8();
    // The overflowing field (host at 10,10; field at +400,+200) and the display:contents one.
    assert_eq!(image.get_pixel(560, 230).0, [128, 128, 128, 255]);
    assert_eq!(image.get_pixel(180, 520).0, [128, 128, 128, 255]);
    assert_eq!(image.get_pixel(1000, 800).0, [255, 255, 255, 255]);
    port.shutdown().await;
}

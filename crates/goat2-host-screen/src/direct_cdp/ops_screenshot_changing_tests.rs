//! Screenshots of public pages that change by themselves, against a real browser.

use crate::direct_cdp::test_support::*;
use base64::Engine as _;
use goat2_contracts::screen_relay::ScreenTabOutcome;
use serde_json::json;

const TRIES: usize = 10;

#[tokio::test]
async fn a_page_that_changes_by_itself_can_be_captured() {
    for (name, page) in [
        (
            "counter",
            r#"<body><p>visitors <b id=c>0</b></p><script>let n=0;setInterval(()=>{c.textContent=++n},5)</script>"#,
        ),
        (
            "rows",
            r#"<body><ul id=l></ul><script>let n=0;setInterval(()=>{const x=document.createElement('li');x.textContent='row '+(++n);l.append(x);if(l.children.length>9)l.firstChild.remove()},5)</script>"#,
        ),
        (
            "style",
            r#"<body><div id=d style="position:absolute;top:50px">moving text</div><script>let n=0;(function f(){d.style.left=(n++%300)+'px';requestAnimationFrame(f)})()</script>"#,
        ),
        (
            "smooth scroll",
            r#"<body><div style="height:20000px">tall text</div><script>let n=0;setInterval(()=>scrollTo({top:(n=n?0:9000),behavior:'smooth'}),700)</script>"#,
        ),
        (
            "animation",
            r#"<body><style>@keyframes m{from{transform:translateX(0)}to{transform:translateX(400px)}}p{animation:m 1s infinite linear}</style><p>animated</p>"#,
        ),
    ] {
        let Some(port) = port_or_skip() else { return };
        let server = Server::start(html(page)).await;
        let tab = open(&port, &server.url("/")).await;
        for _ in 0..TRIES {
            match send(&port, json!({"op": "screenshot", "tabRef": tab})).await {
                ScreenTabOutcome::Ok { .. } => {}
                other => panic!("{name}: {}", refusal(other)),
            }
        }
        port.shutdown().await;
    }
}

/// A red field scrolls through the view: every picture that is taken has it painted over.
#[tokio::test]
async fn a_moving_secret_is_never_in_the_picture() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(
        r#"<body style="margin:0;background:#00ff00"><div style="height:9000px"><input type=password value=hunter2 style="position:absolute;top:2000px;left:0;width:900px;height:4000px;border:0;background:#ff0000"></div>
        <script>let n=0;setInterval(()=>scrollTo({top:(n=n?0:7000),behavior:'smooth'}),500)</script>"#,
    ))
    .await;
    let tab = open(&port, &server.url("/")).await;
    for _ in 0..TRIES {
        let ScreenTabOutcome::Ok {
            value: Some(value), ..
        } = send(&port, json!({"op": "screenshot", "tabRef": tab})).await
        else {
            continue;
        };
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(value.as_value()["base64"].as_str().unwrap())
            .unwrap();
        let image = image::load_from_memory(&bytes).unwrap().to_rgb8();
        assert!(
            !image
                .pixels()
                .any(|p| p.0[0] > 200 && p.0[1] < 60 && p.0[2] < 60)
        );
    }
    port.shutdown().await;
}

/// Another tab in front says nothing about this one. A page that loads behind it is hidden and records no
/// paint, but it is laid out, runs, takes input and can be captured.
#[tokio::test]
async fn a_page_loaded_behind_another_tab_is_captured_and_clicked() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(
        r#"<body style="margin:0;background:#00ff00"><button id=b onclick="document.body.style.background='#0000ff'">go</button><p id=v></p><script>setTimeout(() => { v.textContent = "now " + document.visibilityState; }, 50)</script>"#, // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
    ))
    .await;
    let behind = open(&port, &server.url("/")).await;
    let front = open(&port, &server.url("/")).await;
    let browser = port.running_browser().await.unwrap();
    let id = front["tabId"].as_str().unwrap();
    let session = browser.with_tab(id, |t| t.session_id.clone()).unwrap();
    let to_front = browser.call_session(Some(&session), "Page.bringToFront", json!({}), soon());
    to_front.await.unwrap();
    ok_parts(send(&port, json!({"op": "reload", "tabRef": behind})).await);
    if !read_until(&port, &behind, "now hidden").await {
        // The headless shell gives every tab a window of its own.
        assert!(read_until(&port, &behind, "now visible").await);
    }
    let corner = &|outcome: ScreenTabOutcome| {
        let value = ok_parts(outcome).1.unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(value["base64"].as_str().unwrap())
            .unwrap();
        image::load_from_memory(&bytes)
            .unwrap()
            .to_rgb8()
            .get_pixel(600, 400)
            .0
    };
    let shot = json!({"op": "screenshot", "tabRef": behind});
    assert_eq!(corner(send(&port, shot.clone()).await), [0, 255, 0]);
    let click =
        json!({"op": "click", "tabRef": behind, "target": {"kind": "selector", "selector": "#b"}});
    ok_parts(send(&port, click).await);
    assert!(eventually(|| async { corner(send(&port, shot.clone()).await) == [0, 0, 255] }).await);
    // Tabs of one window that all need a first paint at once do not refuse each other.
    let third = open(&port, &server.url("/")).await;
    let port = &port;
    for _ in 0..3 {
        futures_util::future::join_all([&behind, &front, &third].map(|tab| async move {
            ok_parts(send(port, json!({"op": "reload", "tabRef": tab})).await);
            let shot = send(port, json!({"op": "screenshot", "tabRef": tab})).await;
            assert_eq!(corner(shot), [0, 255, 0]);
        }))
        .await;
    }
    port.shutdown().await;
}

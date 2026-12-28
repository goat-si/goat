//! A viewer's frameCap reaches the browser that draws the frame, over the UI socket and over the binary
//! media stream; without it the frame stays at 960 px.

use super::*;
use crate::screen::live_frames::{BrowserLiveFramePort, BrowserLiveFramesHub};
use crate::screen::relay::TabSend;
use goat2_contracts::screen_relay::{ScreenRelayTabId, ScreenTabRef, ScreenTabRequest};

/// Hands every request to the test and draws nothing.
struct AskedPort(tokio::sync::mpsc::UnboundedSender<Value>);

#[async_trait]
impl BrowserLiveFramePort for AskedPort {
    fn enabled(&self) -> bool {
        true
    }
    fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
        Some(format!("env:{}", thread_id.as_str()))
    }
    fn resolve_live_tab(&self, thread_id: &ThreadId, _: Option<&str>) -> Option<ScreenTabRef> {
        Some(ScreenTabRef {
            thread_id: ThreadId::new(format!("env:{}", thread_id.as_str())),
            tab_id: ScreenRelayTabId::new("tab-1")?,
            generation: 1,
        })
    }
    fn forget_live_tab(&self, _: &ThreadId, _: &str) {}
    async fn send_live_frame(
        &self,
        _: &ThreadId,
        request: ScreenTabRequest,
        _: tokio::time::Instant,
    ) -> TabSend {
        let _ = self.0.send(serde_json::to_value(&request).unwrap());
        TabSend::NoAnswer
    }
}

/// The (frameCap, maxWidth) of the next live frame the browser is asked for.
async fn asked(requests: &mut tokio::sync::mpsc::UnboundedReceiver<Value>) -> (Value, Value) {
    let next = tokio::time::timeout(Duration::from_secs(10), requests.recv());
    let request = next.await.expect("no live frame was asked for").unwrap();
    assert_eq!(request["op"], "live_frame");
    (request["frameCap"].clone(), request["maxWidth"].clone())
}

/// Each viewer's own fields, and what the browser is asked for.
fn viewers() -> [(Value, (Value, Value)); 2] {
    let cap = json!({"dpr": 2.0, "maxWidth": 1920, "maxBytes": 204800});
    [
        (json!({"maxWidth": 1920}), (Value::Null, json!(960))),
        (
            json!({"maxWidth": 1920, "frameCap": cap}),
            (cap.clone(), Value::Null),
        ),
    ]
}

#[tokio::test]
async fn a_frame_cap_reaches_the_browser_over_the_ui_socket() {
    for (fields, expected) in viewers() {
        let (sent, mut requests) = tokio::sync::mpsc::unbounded_channel();
        let (_dir, host, url) = setup().await;
        *host.browser_preview_frames.lock().unwrap() =
            Some(BrowserLiveFramesHub::new(Arc::new(AskedPort(sent))));
        let mut ws = connect(&url).await;
        let mut subscribe = json!({"type": "subscribe_preview_frames", "subId": "pf", "threadId": "t", "surface": "browser"});
        subscribe
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        write(&mut ws, subscribe).await;
        assert_eq!(asked(&mut requests).await, expected, "{fields}");
    }
}

#[tokio::test]
async fn a_frame_cap_reaches_the_browser_over_the_media_stream() {
    use crate::ws::control_media::{CONTROL_MEDIA_TICKET_PATH, CONTROL_MEDIA_WS_PATH, router};
    for (fields, expected) in viewers() {
        let (sent, mut requests) = tokio::sync::mpsc::unbounded_channel();
        let (dir, host, _url) = setup().await;
        *host.browser_preview_frames.lock().unwrap() =
            Some(BrowserLiveFramesHub::new(Arc::new(AskedPort(sent))));
        let app = router(
            host,
            dir.path().to_path_buf(),
            "media-token".to_owned(),
            crate::http_guard::HttpGuard::for_server(0),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let served = tokio::spawn(async move { axum::serve(listener, app).await });
        let mut body = json!({"surface": "browser", "threadId": "t"});
        body.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        let minted = reqwest::Client::new()
            .post(format!("http://{addr}{CONTROL_MEDIA_TICKET_PATH}"))
            .bearer_auth("media-token")
            .json(&body)
            .send()
            .await
            .unwrap();
        let minted: Value = minted.json().await.unwrap();
        let ticket = minted["ticket"].as_str().unwrap();
        let _ws = tokio_tungstenite::connect_async(format!(
            "ws://{addr}{CONTROL_MEDIA_WS_PATH}?ticket={ticket}&surface=browser&threadId=t"
        ))
        .await
        .unwrap();
        assert_eq!(asked(&mut requests).await, expected, "{fields}");
        served.abort();
    }
}

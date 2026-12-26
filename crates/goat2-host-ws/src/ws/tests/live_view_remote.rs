//! "Remote viewer active": this machine's UI socket reads, pauses and cuts remote viewers' browser control
//! (`live_view_remote_guard`) and hears every change (`live_view_remote_changed`).

use super::*;
use crate::screen::live_frames::{BrowserLiveFramePort, BrowserLiveFramesHub};
use crate::screen::relay::TabSend;
use goat2_contracts::LiveViewRemoteViewer;
use goat2_contracts::screen_relay::{
    ScreenRelayTabId, ScreenRelayValue, ScreenTabOutcome, ScreenTabRef, ScreenTabRequest,
};

struct AnsweringPort;

#[async_trait]
impl BrowserLiveFramePort for AnsweringPort {
    fn enabled(&self) -> bool {
        true
    }
    fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
        Some(format!("env:{}", thread_id.as_str()))
    }
    fn resolve_live_tab(&self, thread_id: &ThreadId, tab_id: Option<&str>) -> Option<ScreenTabRef> {
        Some(ScreenTabRef {
            thread_id: ThreadId::new(format!("env:{}", thread_id.as_str())),
            tab_id: ScreenRelayTabId::new(tab_id.unwrap_or("tab-1"))?,
            generation: 1,
        })
    }
    fn forget_live_tab(&self, _thread_id: &ThreadId, _tab_id: &str) {}
    async fn send_live_frame(
        &self,
        _thread_id: &ThreadId,
        request: ScreenTabRequest,
        _deadline: tokio::time::Instant,
    ) -> TabSend {
        match request {
            ScreenTabRequest::HumanTakeControl { .. }
            | ScreenTabRequest::HumanReleaseControl { .. }
            | ScreenTabRequest::HumanInput { .. } => TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: None,
                value: ScreenRelayValue::new(json!({})),
                receipt: None,
                truncated: false,
            }),
            _ => TabSend::Answered(ScreenTabOutcome::Refused {
                reason: goat2_contracts::screen_relay::ScreenTabRefusalReason::CaptureTimeout,
                receipt: None,
                diagnostic: None,
            }),
        }
    }
}

async fn guard(ws: &mut Socket, req: &str, action: &str) -> Value {
    write(
        ws,
        json!({"type": "live_view_remote_guard", "reqId": req, "clientRequestId": format!("c-{req}"), "action": action}),
    )
    .await;
    read_until(ws, |frame| {
        frame["type"] == "command_result" && frame["reqId"] == req
    })
    .await
}

#[tokio::test]
async fn the_local_ui_follows_pauses_and_cuts_a_phones_browser_control() {
    let hub = BrowserLiveFramesHub::new(Arc::new(AnsweringPort));
    let (_dir, host, url) = setup().await;
    *host.browser_preview_frames.lock().unwrap() = Some(hub.clone());
    let mut ws = connect(&url).await;

    let status = guard(&mut ws, "g-status", "status").await;
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(
        status["value"]["liveViewRemote"],
        json!({"sessions": [], "paused": false})
    );

    // A paired phone takes control of a tab (its connection lives elsewhere; the lease is what counts).
    let phone = hub.alloc_control_conn_id();
    hub.take_control_remote(
        phone,
        Arc::new(AtomicBool::new(true)),
        &ThreadId::new("t-remote"),
        Some("tab-1"),
        None,
        LiveViewRemoteViewer::Phone,
    )
    .await
    .expect("phone take");
    let changed = read_until(&mut ws, |frame| frame["type"] == "live_view_remote_changed").await;
    assert_eq!(
        changed["state"],
        json!({"sessions": [{"threadId": "t-remote", "surface": "browser", "tabId": "tab-1", "viewer": "phone"}], "paused": false})
    );

    let paused = guard(&mut ws, "g-pause", "pause").await;
    assert_eq!(
        paused["value"]["liveViewRemote"]["paused"], true,
        "{paused}"
    );
    let refused = hub
        .send_input(
            phone,
            &ThreadId::new("t-remote"),
            Some("tab-1"),
            goat2_contracts::LiveViewInputEvent::Probe { x: 1, y: 1 },
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, "live_view_paused");

    let cut = guard(&mut ws, "g-cut", "cut").await;
    assert_eq!(
        cut["value"]["liveViewRemote"],
        json!({"sessions": [], "paused": false})
    );
    let last = read_until(&mut ws, |frame| {
        frame["type"] == "live_view_remote_changed" && frame["state"]["sessions"] == json!([])
    })
    .await;
    assert_eq!(last["state"]["paused"], false);
}

#[tokio::test]
async fn a_host_without_browser_live_view_reports_no_remote_viewer() {
    let (_dir, _host, url) = setup().await;
    let mut ws = connect(&url).await;
    let cut = guard(&mut ws, "g-cut", "cut").await;
    assert_eq!(cut["ok"], true, "{cut}");
    assert_eq!(
        cut["value"]["liveViewRemote"],
        json!({"sessions": [], "paused": false})
    );
}

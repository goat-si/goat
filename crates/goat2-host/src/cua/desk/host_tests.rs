//! The desk test that drives the WebSocket router (goat2-host-ws's `router` and `phone::phone_frame_allowed`)
//! on a whole host. The rest of the desk tests are goat2-host-core's; this one stays in the facade, declared
//! as `cua::desk::tests` so it keeps its name (PART_HOT Wave 2 W2-core).

use goat2_contracts::ThreadId;

use super::*;
use crate::core::Host;

#[tokio::test]
async fn ws_computer_use_state_and_person_only_stop_resume_end_to_end() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::cua::engine::CuaAppEngine;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use futures_util::{SinkExt, StreamExt};
    use std::sync::Arc;
    use std::time::Duration;

    // Emergency stop is allowed from paired phones; resume remains desktop-only.
    let stop_frame: goat2_contracts::ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "stop_computer_use",
        "reqId": "r-stop",
        "clientRequestId": "c-stop",
        "reason": "Stopped computer use (Esc)"
    }))
    .unwrap();
    let resume_frame: goat2_contracts::ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "resume_computer_use",
        "reqId": "r-resume",
        "clientRequestId": "c-resume"
    }))
    .unwrap();
    assert!(crate::ws::phone::phone_frame_allowed(&stop_frame));
    assert!(!crate::ws::phone::phone_frame_allowed(&resume_frame));

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let desk = Arc::new(HostDesk::default());
    let engine = Arc::new(CuaAppEngine::new(None, None, desk.clone()));
    let mut opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        "/tmp".into(),
    );
    opts.app_engine = Some(engine.clone());
    opts.cua_desk = Some(desk.clone());
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    desk.attach(&host);
    host.start(&[]).await.unwrap();

    // Live wiring of Host::set_agent_cursor_enabled -> CuaAppEngine::set_agent_cursor_enabled.
    assert!(!host.set_agent_cursor_enabled("run-1", false).await);
    assert!(!engine.cursor_config().agent_cursor_enabled);
    assert!(host.set_agent_cursor_enabled("run-1", true).await);
    assert!(engine.cursor_config().agent_cursor_enabled);

    let router = crate::ws::router(Arc::new(host.clone()) as Arc<dyn WsHost>);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token=ui-token"))
        .await
        .unwrap();

    let next_json = async |socket: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >|
           -> serde_json::Value {
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(5), socket.next())
                .await
                .expect("frame in time")
                .expect("open")
                .expect("ok");
            if let tokio_tungstenite::tungstenite::Message::Text(text) = msg {
                let val: serde_json::Value = serde_json::from_str(&text).unwrap();
                if val["type"] != "ping" {
                    return val;
                }
            }
        }
    };

    // On connect, local UI receives the initial computer_use_state frame.
    let initial = next_json(&mut ws).await;
    assert_eq!(initial["type"], "computer_use_state");
    assert_eq!(initial["emergencyStopped"], false);

    // Send stop_computer_use -> live computer_use_state + command_result both reflect emergency stop.
    ws.send(tokio_tungstenite::tungstenite::Message::Text(
        serde_json::to_string(&stop_frame).unwrap().into(),
    ))
    .await
    .unwrap();
    let mut saw_stop_state = false;
    let mut saw_stop_reply = false;
    while !(saw_stop_state && saw_stop_reply) {
        let f = next_json(&mut ws).await;
        match f["type"].as_str() {
            Some("computer_use_state") => {
                assert_eq!(f["emergencyStopped"], true);
                assert_eq!(f["reason"], "Stopped computer use (Esc)");
                assert!(f["stoppedAt"].is_u64());
                saw_stop_state = true;
            }
            Some("command_result") if f["reqId"] == "r-stop" => {
                assert_eq!(f["ok"], true);
                assert_eq!(f["value"]["computerUseState"]["emergencyStopped"], true);
                saw_stop_reply = true;
            }
            _ => {}
        }
    }

    // Diagnostic reflects emergency stop immediately.
    let diag = host.screen_app_diagnostic(&ThreadId::new("t")).await;
    assert!(!diag.available);
    assert_eq!(diag.code, "computer_use_emergency_stopped");

    // A freshly connected second UI client immediately gets emergencyStopped=true.
    let (mut ws2, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token=ui-token"))
        .await
        .unwrap();
    let initial2 = next_json(&mut ws2).await;
    assert_eq!(initial2["type"], "computer_use_state");
    assert_eq!(initial2["emergencyStopped"], true);

    // Send resume_computer_use -> live computer_use_state clears emergency stop on both sockets.
    ws.send(tokio_tungstenite::tungstenite::Message::Text(
        serde_json::to_string(&resume_frame).unwrap().into(),
    ))
    .await
    .unwrap();
    let mut saw_resume_state = false;
    let mut saw_resume_reply = false;
    while !(saw_resume_state && saw_resume_reply) {
        let f = next_json(&mut ws).await;
        match f["type"].as_str() {
            Some("computer_use_state") => {
                assert_eq!(f["emergencyStopped"], false);
                saw_resume_state = true;
            }
            Some("command_result") if f["reqId"] == "r-resume" => {
                assert_eq!(f["ok"], true);
                assert_eq!(f["value"]["computerUseState"]["emergencyStopped"], false);
                saw_resume_reply = true;
            }
            _ => {}
        }
    }
    let resumed2 = next_json(&mut ws2).await;
    assert_eq!(resumed2["type"], "computer_use_state");
    assert_eq!(resumed2["emergencyStopped"], false);

    drop(ws);
    drop(ws2);
    server.abort();
}

//! What a viewer is told when the daemon has no video, a curtain is up, or the phone is gone.
use super::*;

async fn open(
    port: u16,
    query: &str,
    bearer: Option<&str>,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    u16,
> {
    let mut req = format!(
        "ws://127.0.0.1:{port}/api/device/physical-ios/{NATIVE_UDID}/stream.hevc?format=annexb{query}"
    )
    .into_client_request()
    .unwrap();
    req.headers_mut()
        .insert("Origin", "goat2://app".parse().unwrap());
    if let Some(token) = bearer {
        req.headers_mut()
            .insert("Authorization", format!("Bearer {token}").parse().unwrap());
    }
    match tokio_tungstenite::connect_async(req).await {
        Ok((ws, _)) => Ok(ws),
        Err(tokio_tungstenite::tungstenite::Error::Http(res)) => Err(res.status().as_u16()),
        Err(err) => panic!("unexpected connect error: {err}"),
    }
}

#[tokio::test]
async fn a_viewer_that_asks_gets_the_refusal_as_a_frame_and_others_keep_the_http_status() {
    let fake = FakeDaemon::start().await;
    *fake.state.video_support.lock().unwrap() = Some(false);
    let backend = Arc::new(fake.backend());
    let (_base, port, _service, tickets, _input, server) = spawn_native_app(backend).await;
    let ticket = || tickets.mint(Some("goat2://app".into())).unwrap().ticket;

    let mut viewer = open(
        port,
        &format!("&refusals=frame&wsTicket={}", ticket()),
        None,
    )
    .await
    .expect("the refusal arrives on an open socket");
    let refusal = read_json(&mut viewer).await;
    assert_eq!(refusal["ok"], false);
    assert_eq!(refusal["code"], "video_stream_unavailable");
    let closed = tokio::time::timeout(Duration::from_secs(5), viewer.next())
        .await
        .unwrap();
    assert!(matches!(closed, None | Some(Ok(TungMsg::Close(_)))));

    // An older viewer, and a bad ticket that asks for a frame, are refused before the upgrade.
    assert_eq!(
        open(port, &format!("&wsTicket={}", ticket()), None)
            .await
            .err(),
        Some(503)
    );
    assert_eq!(
        open(port, "&refusals=frame&wsTicket=wrong", None)
            .await
            .err(),
        Some(401)
    );
    assert!(fake.ws_requests.lock().unwrap().is_empty());
    server.abort();
}

#[tokio::test]
async fn an_operator_capture_tells_a_curtain_from_a_lock() {
    let fake = FakeDaemon::start().await;
    fake.state
        .screenshot_supported
        .store(true, Ordering::SeqCst);
    fake.state.screenshot_withheld.store(true, Ordering::SeqCst);
    fake.state.screenshot_curtain.store(true, Ordering::SeqCst);
    let backend = fake.backend();
    let code = async || {
        backend
            .daemon_operator_capture(NATIVE_UDID)
            .await
            .unwrap_err()
            .code()
    };
    assert_eq!(code().await, "privacy_curtain_active");
    fake.state.screenshot_secure.store(true, Ordering::SeqCst);
    assert_eq!(code().await, "device_locked");
    fake.state.screenshot_secure.store(false, Ordering::SeqCst);
    *fake.state.lock_state.lock().unwrap() = "locked";
    assert_eq!(code().await, "device_locked");
}

#[tokio::test]
async fn opening_an_unplugged_phone_is_refused() {
    let fake = FakeDaemon::start().await;
    let service = PhysicalIosService::new(Arc::new(fake.backend()));
    service.list_devices().await.unwrap();
    service.check_open_readiness(NATIVE_UDID).await.unwrap();
    fake.state
        .method_errors
        .lock()
        .unwrap()
        .insert("lock_state".into(), ("device_not_found", "gone".to_owned()));
    assert_eq!(
        service.check_open_readiness(NATIVE_UDID).await,
        Err(PhysicalIosError::NotFound)
    );
}

use super::valid_text;

#[test]
fn text_limit_counts_utf16_code_units() {
    assert!(valid_text(&"a".repeat(65_536)));
    assert!(!valid_text(&"a".repeat(65_537)));
    assert!(!valid_text(&"😀".repeat(32_769)));
}

#[tokio::test]
async fn typing_into_focused_input_in_chromium() {
    use crate::direct_cdp::{
        port::{DirectCdpConfig, DirectCdpTabPort},
        process,
    };
    use crate::screen::relay::TabSend;
    use goat2_contracts::screen_relay::{ScreenRelayThreadKey, ScreenTabOutcome, ScreenTabRequest};
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::{Duration, Instant};

    if process::resolve_browser(None, None).is_none() {
        eprintln!("NOT RUN: no Chromium on this machine");
        return;
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buffer = [0; 4096];
        let _ = socket.read(&mut buffer).await;
        let page = "<input autofocus oninput=\"document.querySelector('p').textContent=this.value\"><p></p>";
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            page.len(),
            page
        );
        socket.write_all(reply.as_bytes()).await.unwrap();
    });
    let port = DirectCdpTabPort::new(DirectCdpConfig::for_host(None, None));
    let thread = ScreenRelayThreadKey::new("env:thr").unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let open: ScreenTabRequest =
        serde_json::from_value(json!({"op":"open", "url":format!("http://{address}/")})).unwrap();
    let TabSend::Answered(ScreenTabOutcome::Ok {
        tab_ref: Some(tab), ..
    }) = port.send(&thread, open, deadline, &[]).await
    else {
        panic!("open failed")
    };
    let typing: ScreenTabRequest =
        serde_json::from_value(json!({"op":"type_text", "tabRef":tab, "text":"hello world"}))
            .unwrap();
    let result = port.send(&thread, typing, deadline, &[]).await;
    assert!(
        matches!(result, TabSend::Answered(ScreenTabOutcome::Ok { .. })),
        "typing failed: {result:?}"
    );
    let observe: ScreenTabRequest =
        serde_json::from_value(json!({"op":"observe", "tabRef":tab})).unwrap();
    let observed = port.send(&thread, observe, deadline, &[]).await;
    let observed_value = match observed {
        TabSend::Answered(outcome) => serde_json::to_value(outcome).unwrap(),
        _ => panic!("observe failed"),
    };
    port.shutdown().await;
    assert!(
        observed_value.to_string().contains("hello world"),
        "typing effect missing: {observed_value}"
    );
    server.await.unwrap();
}

use super::{parse_storage_kinds, protected_storage_origin};
use serde_json::json;

#[test]
fn identity_provider_and_payment_origins_keep_their_storage() {
    for url in [
        "https://accounts.google.com/signin",
        "https://google.com/",
        "https://login.microsoftonline.com/x",
        "https://checkout.stripe.com/pay",
        "https://www.paypal.com/",
        "https://accounts.google.com./",
    ] {
        assert!(protected_storage_origin(url), "{url}");
    }
    for url in [
        "https://app.example/home",
        "http://127.0.0.1:3000/",
        "file:///tmp/a",
        "not a url",
    ] {
        assert!(!protected_storage_origin(url), "{url}");
    }
}

#[test]
fn storage_kinds_validate_and_map() {
    assert_eq!(parse_storage_kinds(None).unwrap().len(), 6);
    assert_eq!(
        parse_storage_kinds(Some(&json!(["indexed_db", "session_storage"]))).unwrap(),
        vec!["indexed_db", "session_storage"]
    );
    assert!(parse_storage_kinds(Some(&json!([]))).is_none());
    assert!(parse_storage_kinds(Some(&json!(["cookies", "cookies"]))).is_none());
    assert!(parse_storage_kinds(Some(&json!(["other"]))).is_none());
}

#[tokio::test]
async fn clear_storage_in_real_browser() {
    use crate::direct_cdp::{
        port::{DirectCdpConfig, DirectCdpTabPort},
        process,
    };
    use crate::screen::relay::TabSend;
    use goat2_contracts::screen_relay::{ScreenRelayThreadKey, ScreenTabRequest};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::Instant;
    if process::resolve_browser(None, None).is_none() {
        eprintln!("NOT RUN: no Chromium on this machine");
        return;
    }
    let listener = crate::direct_cdp::test_support::page_listener().await;
    let port_number = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0; 4096];
                let _ = stream.read(&mut buf).await;
                let body = "<html><body><p id='state'></p><script>document.querySelector('#state').textContent = sessionStorage.getItem('test') || 'empty'; sessionStorage.setItem('test', 'present');</script></body></html>";
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    let port = DirectCdpTabPort::new(DirectCdpConfig::for_host(None, None));
    let thread = ScreenRelayThreadKey::new("env:thr").unwrap();
    async fn send(
        port: &DirectCdpTabPort,
        thread: &ScreenRelayThreadKey,
        request: serde_json::Value,
    ) -> serde_json::Value {
        let request: ScreenTabRequest = serde_json::from_value(request).unwrap();
        match port
            .send(
                thread,
                request,
                Instant::now() + Duration::from_secs(30),
                &[],
            )
            .await
        {
            TabSend::Answered(outcome) => serde_json::to_value(outcome).unwrap(),
            other => panic!("not answered: {other:?}"),
        }
    }
    let opened = send(
        &port,
        &thread,
        json!({"op":"open", "url":format!("http://127.0.0.1:{port_number}/")}),
    )
    .await;
    assert_eq!(opened["kind"], "ok", "{opened}");
    let tab = opened["tabRef"].clone();
    let no_dialog = send(
        &port,
        &thread,
        json!({"op":"dialog", "tabRef":tab, "accept":true}),
    )
    .await;
    assert_eq!(no_dialog["kind"], "refused", "{no_dialog}");
    assert_eq!(no_dialog["reason"], "unavailable", "{no_dialog}");
    let reload = send(&port, &thread, json!({"op":"reload", "tabRef":tab})).await;
    assert_eq!(reload["kind"], "ok", "{reload}");
    let before = send(&port, &thread, json!({"op":"observe", "tabRef":tab})).await;
    assert!(before.to_string().contains("present"), "{before}");
    let cleared = send(
        &port,
        &thread,
        json!({"op":"clear_storage", "tabRef":tab, "storages":["session_storage"]}),
    )
    .await;
    assert_eq!(cleared["kind"], "ok", "{cleared}");
    let reload = send(&port, &thread, json!({"op":"reload", "tabRef":tab})).await;
    assert_eq!(reload["kind"], "ok", "{reload}");
    let after = send(&port, &thread, json!({"op":"observe", "tabRef":tab})).await;
    assert!(after.to_string().contains("empty"), "{after}");
    port.shutdown().await;
    server.abort();
}

//! URL waits: matching, missing text, blocked addresses and redirects, error backoff.

use super::*;

#[tokio::test]
async fn url_matches_and_blocked_redirects_remain_latched() {
    for blocked in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (host, caller) = fixture(dir.path()).await;
        let (url, reply, server) = mock_server().await;
        host.bot_services().waits.lock().unwrap().allow_loopback = true;
        let wait = value(wait_until(&host, &caller, url_args(url, false)).await);
        let id = wait["waitId"].as_str().unwrap().to_owned();
        fill_outbox(&host, &caller);
        *reply.lock().unwrap() = if blocked {
            response("302 Found", "Location: http://169.254.169.254/\r\n", "")
        } else {
            response("200 OK", "", "needle")
        };
        let now = chrono::Utc::now() + chrono::Duration::seconds(65);
        tick_once(&host, now).await;
        let expected = if blocked { "ssrf_blocked" } else { "matched" };
        assert_eq!(
            serde_json::to_value(&host.bot_services().waits.lock().unwrap().entries[0]).unwrap()["firedReason"],
            expected
        );
        *reply.lock().unwrap() = response("200 OK", "", "absent");
        tick_once(&host, now + chrono::Duration::seconds(65)).await;
        assert_eq!(
            serde_json::to_value(&host.bot_services().waits.lock().unwrap().entries[0]).unwrap()["firedReason"],
            expected
        );
        let old = {
            let mut state = host.bot_services().waits.lock().unwrap();
            state.fence_refused = false;
            state.pending[0].clone()
        };
        deliver(&host, old, now).await;
        host.bot_services().waits.lock().unwrap().fence_refused = true;
        tick_once(&host, now + chrono::Duration::seconds(130)).await;
        assert!(
            host.bot_services()
                .waits
                .lock()
                .unwrap()
                .pending
                .iter()
                .any(|wake| wake.wait_id == id && wake.reason == expected)
        );
        server.abort();
        host.shutdown().await;
    }
}

#[tokio::test]
async fn latched_match_survives_restart_and_expiry_then_delivers() {
    let dir = tempfile::tempdir().unwrap();
    let (host, caller) = fixture(dir.path()).await;
    let path = dir.path().join("restart-latch");
    let wait = value(wait_until(&host, &caller, args(&path, None)).await);
    let id = wait["waitId"].as_str().unwrap().to_owned();
    fill_outbox(&host, &caller);
    fs::write(&path, b"ready").unwrap();
    let now = chrono::Utc::now() + chrono::Duration::seconds(10);
    tick_once(&host, now).await;
    let saved: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.path().join("bot-waits.json")).unwrap()).unwrap();
    assert_eq!(saved["waits"][0]["firedReason"], "matched");
    let fired_at = saved["waits"][0]["firedAt"].as_str().unwrap().to_owned();
    fs::remove_file(path).unwrap();
    {
        host.bot_services().waits.lock().unwrap().entries[0].expires_at =
            (now + chrono::Duration::seconds(1)).to_rfc3339();
    }
    host.shutdown().await;
    drop(host);
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let fake = Arc::new(crate::engine::fake::FakeEngine::new(
        crate::engine::fake::FakeScript {
            auto_finish: false,
            ..Default::default()
        },
    ));
    let host = Host::open(
        {
            let mut opts = crate::core::HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "t".into(),
                "/tmp".into(),
            );
            opts.bot_runtime = Some(crate::BotService::FACTORY);
            opts
        },
        Arc::new(store),
        fake,
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    assert_eq!(
        serde_json::to_value(&host.bot_services().waits.lock().unwrap().entries[0]).unwrap()["firedReason"],
        "matched"
    );
    let old = host.bot_services().waits.lock().unwrap().pending[0].clone();
    deliver(&host, old, now).await;
    host.bot_services().waits.lock().unwrap().fence_refused = true;
    tick_once(&host, now + chrono::Duration::seconds(20)).await;
    let wake = host
        .bot_services()
        .waits
        .lock()
        .unwrap()
        .pending
        .iter()
        .find(|wake| wake.wait_id == id)
        .unwrap()
        .clone();
    assert_eq!(wake.reason, "matched");
    assert_eq!(wake.fired_at.as_deref(), Some(fired_at.as_str()));
    host.bot_services().waits.lock().unwrap().fence_refused = false;
    deliver(&host, wake, now + chrono::Duration::seconds(21)).await;
    let key = format!("bot-wait:{id}:matched");
    assert!(host.store().read_after(&caller.thread_id, 0).unwrap().iter().any(|line| matches!(&line.event, goat2_contracts::LogEvent::InputAccepted(a) if a.client_request_id == key)));
    host.shutdown().await;
}

#[tokio::test]
async fn oldest_latched_wait_gets_the_first_available_slot() {
    let dir = tempfile::tempdir().unwrap();
    let (host, caller) = fixture(dir.path()).await;
    let newer =
        value(wait_until(&host, &caller, args(&dir.path().join("newer"), None)).await)["waitId"]
            .as_str()
            .unwrap()
            .to_owned();
    let older =
        value(wait_until(&host, &caller, args(&dir.path().join("older"), None)).await)["waitId"]
            .as_str()
            .unwrap()
            .to_owned();
    fill_outbox(&host, &caller);
    let now = chrono::DateTime::from_timestamp(chrono::Utc::now().timestamp(), 0).unwrap();
    fire(
        &host,
        &newer,
        "matched",
        now + chrono::Duration::microseconds(2),
    );
    fire(
        &host,
        &older,
        "matched",
        now + chrono::Duration::microseconds(1),
    );
    let old = {
        let mut state = host.bot_services().waits.lock().unwrap();
        state.fence_refused = false;
        state.pending[0].clone()
    };
    deliver(&host, old, now).await;
    host.bot_services().waits.lock().unwrap().fence_refused = true;
    tick_once(&host, now + chrono::Duration::seconds(3)).await;
    {
        let state = host.bot_services().waits.lock().unwrap();
        assert!(state.pending.iter().any(|wake| wake.wait_id == older));
        assert!(state.entries.iter().any(|wait| wait.wait_id == newer));
    }
    host.shutdown().await;
}

#[tokio::test]
async fn missing_url_waits_until_text_has_been_seen() {
    let dir = tempfile::tempdir().unwrap();
    let (host, caller) = fixture(dir.path()).await;
    let (url, reply, server) = mock_server().await;
    {
        let mut state = host.bot_services().waits.lock().unwrap();
        state.allow_loopback = true;
        state.fence_refused = true;
    }
    let wait = value(wait_until(&host, &caller, url_args(url, true)).await);
    assert_eq!(wait["sawText"], false);
    let now = chrono::Utc::now();
    tick_once(&host, now + chrono::Duration::seconds(65)).await;
    assert!(!host.bot_services().waits.lock().unwrap().entries[0].saw_text);
    *reply.lock().unwrap() = response("200 OK", "", "needle");
    tick_once(&host, now + chrono::Duration::seconds(130)).await;
    assert!(host.bot_services().waits.lock().unwrap().entries[0].saw_text);
    *reply.lock().unwrap() = response("200 OK", "", "absent");
    tick_once(&host, now + chrono::Duration::seconds(195)).await;
    {
        let state = host.bot_services().waits.lock().unwrap();
        assert!(state.entries.is_empty());
        assert_eq!(state.pending[0].reason, "matched");
    }
    server.abort();
    host.shutdown().await;
}

#[tokio::test]
async fn blocked_addresses_and_redirects_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let (host, caller) = fixture(dir.path()).await;
    for url in ["http://169.254.169.254/", "http://[::ffff:127.0.0.1]/"] {
        assert_eq!(
            reason(wait_until(&host, &caller, url_args(url.into(), false)).await),
            "ssrf_blocked"
        );
    }
    let (url, reply, server) = mock_server().await;
    {
        let mut state = host.bot_services().waits.lock().unwrap();
        state.allow_loopback = true;
        state.fence_refused = true;
    }
    value(wait_until(&host, &caller, url_args(url, false)).await);
    *reply.lock().unwrap() = response("302 Found", "Location: http://169.254.169.254/\r\n", "");
    tick_once(&host, chrono::Utc::now() + chrono::Duration::seconds(65)).await;
    assert_eq!(
        host.bot_services().waits.lock().unwrap().pending[0].reason,
        "ssrf_blocked"
    );
    server.abort();
    host.shutdown().await;
}

#[tokio::test]
async fn url_errors_back_off_and_success_resets() {
    let dir = tempfile::tempdir().unwrap();
    let (host, caller) = fixture(dir.path()).await;
    let (url, reply, server) = mock_server().await;
    host.bot_services().waits.lock().unwrap().allow_loopback = true;
    *reply.lock().unwrap() = response("503 Unavailable", "", "");
    value(wait_until(&host, &caller, url_args(url, false)).await);
    assert_eq!(
        host.bot_services().waits.lock().unwrap().entries[0].backoff_ms,
        60_000
    );
    {
        let state = host.bot_services().waits.lock().unwrap();
        let entry = &state.entries[0];
        let created = chrono::DateTime::parse_from_rfc3339(&entry.created_at).unwrap();
        let next = chrono::DateTime::parse_from_rfc3339(&entry.next_poll_at).unwrap();
        assert_eq!((next - created).num_seconds(), 60);
    }
    let now = chrono::Utc::now();
    tick_once(&host, now + chrono::Duration::seconds(65)).await;
    assert_eq!(
        host.bot_services().waits.lock().unwrap().entries[0].backoff_ms,
        120_000
    );
    assert_next_poll(&host, now + chrono::Duration::seconds(65), 120);
    *reply.lock().unwrap() = response("429 Too Many Requests", "Retry-After: 600\r\n", "");
    tick_once(&host, now + chrono::Duration::seconds(190)).await;
    assert_eq!(
        host.bot_services().waits.lock().unwrap().entries[0].backoff_ms,
        600_000
    );
    assert_next_poll(&host, now + chrono::Duration::seconds(190), 600);
    tick_once(&host, now + chrono::Duration::seconds(795)).await;
    assert_eq!(
        host.bot_services().waits.lock().unwrap().entries[0].backoff_ms,
        900_000
    );
    assert_next_poll(&host, now + chrono::Duration::seconds(795), 900);
    *reply.lock().unwrap() = response("200 OK", "", "absent");
    tick_once(&host, now + chrono::Duration::seconds(1700)).await;
    assert_eq!(
        host.bot_services().waits.lock().unwrap().entries[0].backoff_ms,
        60_000
    );
    assert_next_poll(&host, now + chrono::Duration::seconds(1700), 60);
    *reply.lock().unwrap() = response("503 Unavailable", "", "");
    tick_once(&host, now + chrono::Duration::seconds(1765)).await;
    assert_next_poll(&host, now + chrono::Duration::seconds(1765), 120);
    server.abort();
    host.shutdown().await;
}

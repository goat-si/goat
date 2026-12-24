//! #5560: removing an MCP server, or changing its URL, signs its OAuth record out as a sign-out would: the tokens are
//! revoked at the authorization server (RFC 7009) and the sealed record is deleted. A sign-in never replaces an old
//! record unrevoked, and a sign-in already started at the new URL is never ended by the cleanup.

use std::time::Duration;

use goat2_host_secrets::mcp_oauth_store::McpOAuthRecord;

use super::*;

fn remove_server(e: &Env) {
    e.settings
        .update(|s| {
            s.mcp_servers.remove("fake");
        })
        .unwrap();
}

fn set_server(e: &Env, enabled: bool, url: String) {
    e.settings
        .update(|s| {
            s.mcp_servers.insert(
                "fake".into(),
                McpServerConfig::Http {
                    enabled,
                    url,
                    headers: BTreeMap::new(),
                },
            );
        })
        .unwrap();
}

fn record_of(e: &Env) -> Option<McpOAuthRecord> {
    McpOAuthTokenStore::open(e.dir.path())
        .unwrap()
        .load("fake")
        .unwrap()
}

fn revocations(s: &S) -> usize {
    s.revocations.load(Ordering::SeqCst)
}

/// Waits for the broker's next sign-in state change (bounded, so a change that never comes fails the test).
async fn next_change(changes: &mut tokio::sync::watch::Receiver<u64>, what: &str) {
    tokio::time::timeout(Duration::from_secs(10), changes.changed())
        .await
        .unwrap_or_else(|_| panic!("no sign-in change: {what}"))
        .unwrap();
}

#[tokio::test]
async fn removing_a_server_revokes_its_tokens_and_deletes_its_record() {
    let e = env().await;
    signed_in(&e).await;
    remove_server(&e);
    assert_eq!(e.broker.reconcile_records().await, 1);
    assert_eq!(revocations(&e.fake), 2, "refresh and access token revoked");
    assert!(record_of(&e).is_none());
    assert_eq!(e.broker.reconcile_records().await, 0, "nothing left to do");
}

#[tokio::test]
async fn retargeting_a_server_revokes_its_tokens_and_deletes_its_record() {
    let e = env().await;
    signed_in(&e).await;
    set_server(&e, true, "https://elsewhere.example/mcp".into());
    assert_eq!(e.broker.reconcile_records().await, 1);
    assert_eq!(revocations(&e.fake), 2);
    assert!(record_of(&e).is_none());
    assert_eq!(state_of(&e), McpOAuthState::SignedOut);
}

#[tokio::test]
async fn a_matching_or_turned_off_server_keeps_its_record() {
    let e = env().await;
    signed_in(&e).await;
    assert_eq!(e.broker.reconcile_records().await, 0);
    set_server(&e, false, format!("{}/mcp", base(&e.fake)));
    assert_eq!(
        e.broker.reconcile_records().await,
        0,
        "turned off, not removed"
    );
    assert_eq!(revocations(&e.fake), 0);
    assert!(record_of(&e).is_some());
}

#[tokio::test]
async fn a_sign_in_at_the_new_url_revokes_the_old_record_first_and_a_late_reconcile_keeps_it() {
    let e = env().await;
    signed_in(&e).await;
    let other = fake().await;
    let new_url = format!("{}/mcp", base(&other));
    set_server(&e, true, new_url.clone());
    // The reconcile for this change has not run yet: the sign-in retires the old record itself before it starts.
    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    assert_eq!(
        revocations(&e.fake),
        2,
        "the old tokens are revoked before new ones exist"
    );
    assert!(record_of(&e).is_none());
    // The late reconcile leaves the sign-in under way at the new URL alone.
    assert_eq!(e.broker.reconcile_records().await, 0);
    let cb = browser(&started.authorization_url).await;
    assert_eq!(e.broker.complete_login(cb).await.unwrap(), "fake");
    assert_eq!(e.broker.reconcile_records().await, 0);
    assert_eq!(revocations(&other), 0);
    assert_eq!(record_of(&e).unwrap().server_url, new_url);
    assert_eq!(state_of(&e), McpOAuthState::Connected);
}

#[tokio::test]
async fn a_code_exchange_finishing_after_a_url_change_stores_nothing_and_revokes_its_tokens() {
    let e = env().await;
    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    let cb = browser(&started.authorization_url).await;
    set_server(&e, true, "https://elsewhere.example/mcp".into());
    assert_eq!(
        e.broker.complete_login(cb).await.unwrap_err(),
        McpOAuthErrorCode::InvalidState
    );
    assert_eq!(e.fake.code_exchanges.load(Ordering::SeqCst), 1);
    assert!(record_of(&e).is_none());
    assert_eq!(revocations(&e.fake), 2, "the fresh tokens are revoked");
}

#[tokio::test]
async fn a_refresh_racing_a_url_change_leaves_no_record_behind() {
    let e = env().await;
    signed_in(&e).await;
    let current = e.broker.access_token("fake").await.unwrap();
    let refresh = {
        let broker = e.broker.clone();
        tokio::spawn(async move { broker.refresh("fake", &current).await })
    };
    tokio::time::timeout(Duration::from_secs(10), e.fake.refresh_entered.notified())
        .await
        .expect("the refresh reaches the token endpoint");
    set_server(&e, true, "https://elsewhere.example/mcp".into());
    // The refresh finds the URL changed once its token call returns, and signs the fresh tokens out itself.
    assert_eq!(
        refresh.await.unwrap().unwrap_err(),
        McpOAuthErrorCode::Refresh
    );
    assert!(record_of(&e).is_none());
    assert_eq!(revocations(&e.fake), 2, "the refreshed tokens are revoked");
    assert_eq!(e.broker.reconcile_records().await, 0, "nothing left behind");
}

/// Writes bytes no seal opens over the server's record (another seal key, a damaged file).
fn damage_record(e: &Env) {
    let file = e.dir.path().join("secrets").join(format!(
        "{}.bin",
        goat2_host_secrets::mcp_oauth_store::record_name("fake")
    ));
    std::fs::write(file, [1u8; 64]).unwrap();
}

#[tokio::test]
async fn a_record_that_cannot_be_opened_never_blocks_a_new_sign_in() {
    let e = env().await;
    signed_in(&e).await;
    damage_record(&e);
    assert_eq!(
        e.broker.reconcile_records().await,
        0,
        "a configured server's record is left"
    );
    signed_in(&e).await;
    assert_eq!(state_of(&e), McpOAuthState::Connected);
    assert!(record_of(&e).is_some());
}

#[tokio::test]
async fn an_unreadable_record_of_a_removed_server_is_deleted() {
    let e = env().await;
    signed_in(&e).await;
    damage_record(&e);
    remove_server(&e);
    assert_eq!(e.broker.reconcile_records().await, 1);
    assert!(record_of(&e).is_none());
    assert_eq!(
        revocations(&e.fake),
        0,
        "nothing it holds can be read, so nothing is revoked"
    );
    assert_eq!(e.broker.reconcile_records().await, 0);
}

#[tokio::test]
async fn the_settings_watcher_signs_out_a_removed_server() {
    let e = env().await;
    signed_in(&e).await;
    let mut changes = e.broker.watch_changes();
    changes.borrow_and_update();
    let task = e.broker.spawn_record_reconcile();
    remove_server(&e);
    while record_of(&e).is_some() {
        next_change(&mut changes, "the watcher signs the removed server out").await;
    }
    assert_eq!(revocations(&e.fake), 2);
    task.abort();
}

#[tokio::test]
async fn unreadable_settings_sign_out_nothing() {
    let e = env().await;
    signed_in(&e).await;
    std::fs::write(e.dir.path().join("settings.json"), b"{ not settings").unwrap();
    let unreadable = Arc::new(SettingsStore::open(e.dir.path()));
    assert!(!unreadable.is_authoritative());
    let broker = McpOAuthBroker::new(
        McpOAuthTokenStore::open(e.dir.path()).unwrap(),
        unreadable,
        NetGuard::system(),
    );
    assert_eq!(broker.reconcile_records().await, 0);
    assert!(record_of(&e).is_some());
    assert_eq!(revocations(&e.fake), 0);
}

/// #5720: while one MCP server entry cannot be read, the settings still speak for every other server. A known server
/// whose URL changed is signed out (revoked, never replaced unrevoked by a new sign-in), and the record of the entry
/// that cannot be read is neither revoked nor swept.
#[tokio::test]
async fn an_unreadable_mcp_entry_keeps_its_record_and_the_other_servers_are_still_reconciled() {
    let e = env().await;
    signed_in(&e).await;
    let store = McpOAuthTokenStore::open(e.dir.path()).unwrap();
    let mut broken = record_of(&e).unwrap();
    broken.server = "broken".into();
    store.save(&broken).unwrap();
    let path = e.dir.path().join("settings.json");
    let mut file: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let servers = file["settings"]["mcpServers"].as_object_mut().unwrap();
    servers["fake"]["url"] = "https://elsewhere.example/mcp".into();
    servers.insert(
        "broken".into(),
        serde_json::json!({"transport": "http", "enabled": true, "url": 5}),
    );
    std::fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
    let partial = Arc::new(SettingsStore::open(e.dir.path()));
    assert!(!partial.is_authoritative());
    assert!(partial.knows_mcp_server("fake") && !partial.knows_mcp_server("broken"));
    let broker = McpOAuthBroker::new(
        McpOAuthTokenStore::open(e.dir.path()).unwrap(),
        partial,
        NetGuard::system(),
    );
    assert_eq!(
        broker.reconcile_records().await,
        1,
        "the retargeted server is signed out"
    );
    assert_eq!(
        revocations(&e.fake),
        2,
        "its refresh and access token are revoked"
    );
    assert!(record_of(&e).is_none());
    let kept = McpOAuthTokenStore::open(e.dir.path())
        .unwrap()
        .load("broken")
        .unwrap();
    assert!(kept.is_some(), "the unreadable entry keeps its record");
    assert_eq!(broker.reconcile_records().await, 0, "nothing left to do");
    assert_eq!(revocations(&e.fake), 2);
}

#[tokio::test]
async fn a_record_saved_before_the_index_existed_is_still_revoked_when_its_server_goes() {
    let e = env().await;
    signed_in(&e).await;
    std::fs::remove_file(e.dir.path().join("secrets").join("mcp-oauth-index.bin")).unwrap();
    // Still configured and matching: kept, and named in the index from now on.
    assert_eq!(e.broker.reconcile_records().await, 0);
    remove_server(&e);
    assert_eq!(e.broker.reconcile_records().await, 1);
    assert_eq!(revocations(&e.fake), 2);
    assert!(record_of(&e).is_none());
}

#[tokio::test]
async fn signing_in_again_at_the_same_url_keeps_the_registration_and_revokes_nothing() {
    let e = env().await;
    signed_in(&e).await;
    signed_in(&e).await;
    assert_eq!(e.fake.registrations.load(Ordering::SeqCst), 1);
    assert_eq!(revocations(&e.fake), 0);
    assert_eq!(state_of(&e), McpOAuthState::Connected);
}

#[tokio::test]
async fn revocation_retries_after_network_outage_and_host_restart_without_authenticating() {
    use std::sync::atomic::AtomicUsize;

    let e = env().await;
    signed_in(&e).await;

    // Reserve an ephemeral loopback port, then drop the listener so it is unreachable during
    // removal (simulating a network outage on the revocation endpoint).
    let probe_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let revoke_addr = probe_listener.local_addr().unwrap();
    drop(probe_listener);

    let store = McpOAuthTokenStore::open(e.dir.path()).unwrap();
    let mut rec = store.load("fake").unwrap().expect("signed in record");
    rec.revocation_endpoint = Some(format!("http://{revoke_addr}/revoke"));
    store.save(&rec).unwrap();

    // Remove server while revocation endpoint is unreachable.
    remove_server(&e);
    assert_eq!(e.broker.reconcile_records().await, 1);

    // Live record is gone (cannot authenticate), while pending revocation is durably queued.
    assert!(record_of(&e).is_none());
    let pending = store.list_pending_revocations().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].server, "fake");
    assert!(pending[0].refresh_token.is_some());
    assert!(pending[0].access_token.is_some());

    // Restore the revocation endpoint on the same loopback address and simulate a host restart.
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_route = Arc::clone(&hits);
    let app = axum::Router::new().route(
        "/revoke",
        axum::routing::post(move || {
            let hits = Arc::clone(&hits_route);
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                axum::http::StatusCode::OK
            }
        }),
    );
    let restored_listener = tokio::net::TcpListener::bind(revoke_addr).await.unwrap();
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(restored_listener, app).await;
    });

    let restarted_broker = Arc::new(McpOAuthBroker::new(
        McpOAuthTokenStore::open(e.dir.path()).unwrap(),
        Arc::new(SettingsStore::open(e.dir.path())),
        NetGuard::system(),
    ));
    let mut changes = restarted_broker.watch_changes();
    let reconcile_task = restarted_broker.spawn_record_reconcile();
    tokio::time::timeout(std::time::Duration::from_secs(5), changes.changed())
        .await
        .expect("reconcile task must complete pending revocation after restart")
        .expect("change watcher open");
    reconcile_task.abort();
    server_task.abort();

    assert_eq!(
        hits.load(Ordering::SeqCst),
        2,
        "both refresh_token and access_token must be revoked after restart and recovery"
    );
    assert!(
        store.list_pending_revocations().unwrap().is_empty(),
        "pending revocation must be removed once upstream accepts"
    );
    assert!(record_of(&e).is_none());
}

#[tokio::test]
async fn crash_between_pending_persist_and_live_remove_never_authenticates_stale_or_deletes_newer()
{
    use goat2_host_secrets::mcp_oauth_store::PendingMcpRevocation;

    let e = env().await;
    signed_in(&e).await;
    let store = McpOAuthTokenStore::open(e.dir.path()).unwrap();
    let old_rec = store.load("fake").unwrap().expect("signed in record");

    // Simulate crash AFTER save_pending_revocation and BEFORE store.remove("fake").
    let pending = PendingMcpRevocation::from_record(&old_rec, "crash-id-1".into(), 1_000)
        .expect("record has revocation endpoint");
    store.save_pending_revocation(&pending).unwrap();

    // Loading the live record must purge the stale matching record and refuse authentication.
    assert!(
        store.load("fake").unwrap().is_none(),
        "stale live record matching a pending revocation must never authenticate"
    );

    // A newer sign-in with different tokens for the same server must NOT be deleted by the older
    // pending revocation.
    let mut newer_rec = old_rec;
    newer_rec.access_token = "brand-new-access-token".into();
    newer_rec.refresh_token = Some("brand-new-refresh-token".into());
    store.save(&newer_rec).unwrap();

    let loaded = store
        .load("fake")
        .unwrap()
        .expect("newer sign-in preserved");
    assert_eq!(loaded.access_token, "brand-new-access-token");
}

/// Queues a due revocation at an endpoint answering `status`, makes the secrets folder read-only (a
/// full disk looks the same) and lets the retry loop run. Returns the requests it sent, or None
/// where the folder cannot be made read-only (root).
#[cfg(unix)]
async fn requests_with_an_unwritable_store(status: axum::http::StatusCode) -> Option<usize> {
    use std::os::unix::fs::PermissionsExt as _;
    let e = env().await;
    signed_in(&e).await;
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&hits);
    let app = axum::Router::new().route(
        "/revoke",
        axum::routing::post(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            async move { status }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/revoke", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let store = McpOAuthTokenStore::open(e.dir.path()).unwrap();
    let mut rec = store.load("fake").unwrap().expect("signed in record");
    rec.revocation_endpoint = Some(endpoint);
    let pending = goat2_host_secrets::mcp_oauth_store::PendingMcpRevocation::from_record(
        &rec,
        "due-1".into(),
        crate::oauth::now_ms(),
    )
    .expect("a revocation endpoint and two tokens");
    store.save_pending_revocation(&pending).unwrap();
    let secrets = e.dir.path().join("secrets");
    let mode = |mode| std::fs::set_permissions(&secrets, std::fs::Permissions::from_mode(mode));
    mode(0o500).unwrap();
    if std::fs::write(secrets.join("probe"), b"x").is_ok() {
        eprintln!("skipped: this user writes to a read-only folder");
        return None;
    }
    let retries = e.broker.spawn_record_reconcile();
    // Both tokens were sent once: only what follows them is measured.
    for _ in 0..1_000 {
        if hits.load(Ordering::SeqCst) >= 2 {
            break;
        }
        // discipline-allow: test-fixed-sleep bounded polling for the first two requests
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    // discipline-allow: test-fixed-sleep the window in which a loop without a wait sends hundreds
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    retries.abort();
    server.abort();
    mode(0o700).unwrap();
    Some(hits.load(Ordering::SeqCst))
}

/// The new backoff could not be written, so the file still said "due now" and the loop, woken by its
/// own attempt, sent the tokens again as fast as the server answered.
#[cfg(unix)]
#[tokio::test]
async fn a_revocation_whose_backoff_cannot_be_saved_still_backs_off() {
    let sent = requests_with_an_unwritable_store(axum::http::StatusCode::SERVICE_UNAVAILABLE).await;
    if let Some(sent) = sent {
        // Two tokens, in the first pass and in the forced one at startup.
        assert!((2..=4).contains(&sent), "{sent} requests in 1.5 s");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_finished_revocation_that_cannot_be_removed_is_not_sent_again() {
    let sent = requests_with_an_unwritable_store(axum::http::StatusCode::OK).await;
    if let Some(sent) = sent {
        assert_eq!(sent, 2, "each token once");
    }
}

#[tokio::test]
async fn dns_resolution_failure_keeps_pending_revocation_for_retry() {
    let e = env().await;
    signed_in(&e).await;

    let store = McpOAuthTokenStore::open(e.dir.path()).unwrap();
    let mut rec = store.load("fake").unwrap().expect("signed in record");
    // RFC 2606 `.invalid` TLD always fails DNS resolution (GuardRefusal::Resolve).
    rec.revocation_endpoint = Some("https://oauth-offline.invalid/revoke".into());
    store.save(&rec).unwrap();

    remove_server(&e);
    assert_eq!(e.broker.reconcile_records().await, 1);
    assert!(record_of(&e).is_none());

    let pending = store.list_pending_revocations().unwrap();
    assert_eq!(
        pending.len(),
        1,
        "DNS resolution failure during offline outage must keep pending revocation for retry"
    );
    assert_eq!(pending[0].attempts, 1);
    assert!(pending[0].refresh_token.is_some());
    assert!(pending[0].access_token.is_some());
}

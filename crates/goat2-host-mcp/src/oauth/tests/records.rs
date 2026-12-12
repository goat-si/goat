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

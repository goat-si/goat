//! Refreshes that finish late, and writers in other processes.

use super::*;
use crate::mcp_oauth_store::tests::record;

fn refreshed(from: &McpOAuthRecord) -> McpOAuthRecord {
    let mut next = record(&from.server);
    next.access_token = "CANARY-access-refreshed".into();
    next.refresh_token = Some("CANARY-refresh-refreshed".into());
    next.updated_at_ms = from.updated_at_ms + 10;
    next
}

fn signed_in_again(server: &str) -> McpOAuthRecord {
    let mut next = record(server);
    next.access_token = "CANARY-access-new-sign-in".into();
    next.updated_at_ms = 5;
    next
}

#[test]
fn a_refresh_replaces_only_the_session_it_came_from() {
    let dir = tempfile::tempdir().unwrap();
    let store = McpOAuthTokenStore::open(dir.path()).unwrap();
    store.save(&record("linear")).unwrap();
    let from = store.load("linear").unwrap().unwrap();
    let next = refreshed(&from);
    let saved = store.save_refreshed(&from.session(), &next).unwrap();
    assert_eq!(saved, RefreshSaved::Saved);
    assert_eq!(store.load("linear").unwrap(), Some(refreshed(&from)));
    // The same save again, after an error that came once the record was written.
    let saved = store.save_refreshed(&from.session(), &next).unwrap();
    assert_eq!(saved, RefreshSaved::Saved);

    // The person signed in again while an older refresh was on its way.
    store.save(&signed_in_again("linear")).unwrap();
    let late = store.save_refreshed(&from.session(), &next).unwrap();
    assert_eq!(late, RefreshSaved::Superseded);
    assert_eq!(
        store.load("linear").unwrap(),
        Some(signed_in_again("linear"))
    );

    // The person signed out: the refresh must not sign in again.
    store.remove("linear").unwrap();
    let late = store.save_refreshed(&from.session(), &next).unwrap();
    assert_eq!(late, RefreshSaved::Superseded);
    assert_eq!(store.load("linear").unwrap(), None);
    assert!(store.indexed_servers().unwrap().is_empty());
}

#[test]
fn a_session_is_its_tokens_client_time_and_account() {
    let session = record("linear").session();
    assert!(session == record("linear").session());
    let changed: [fn(&mut McpOAuthRecord); 7] = [
        |r| r.server = "linear2".into(),
        |r| r.account_id = Some("work".into()),
        |r| r.client_id = "client-2".into(),
        |r| r.access_token.push('x'),
        |r| r.refresh_token = None,
        |r| r.refresh_token = Some(String::new()),
        |r| r.updated_at_ms += 1,
    ];
    for (n, change) in changed.into_iter().enumerate() {
        let mut other = record("linear");
        change(&mut other);
        assert!(session != other.session(), "change {n}");
    }
    assert!(!format!("{session:?}").contains("CANARY"));
}

#[test]
fn a_refresh_for_another_record_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = McpOAuthTokenStore::open(dir.path()).unwrap();
    store.save(&record("linear")).unwrap();
    store.save(&record("github")).unwrap();
    let from = record("linear").session();
    let saved = store.save_refreshed(&from, &refreshed(&record("github")));
    assert_eq!(saved.unwrap(), RefreshSaved::Superseded);
    assert_eq!(store.load("github").unwrap(), Some(record("github")));
}

fn pending(id: &str) -> PendingMcpRevocation {
    let mut live = record("linear");
    live.revocation_endpoint = Some("https://auth.example.com/revoke".into());
    PendingMcpRevocation::from_record(&live, id.into(), 7).unwrap()
}

/// Another process keeps the store's lock: every write waits for it and then says so, with nothing written.
#[test]
fn connector_secrets_and_revocations_wait_for_the_stores_lock() {
    let dir = tempfile::tempdir().unwrap();
    let open = || McpOAuthTokenStore::open(dir.path()).unwrap();
    let store = open();
    store
        .save_sealed_connector_secret("kept-key", b"value")
        .unwrap();
    store.save_pending_revocation(&pending("kept")).unwrap();
    let lock = dir.path().join("secrets/mcp-oauth-store.lock");
    let held = crate::file_lock::FileLock::try_acquire(&lock)
        .unwrap()
        .unwrap();
    std::thread::scope(|scope| {
        // One handle each, so that they wait for the file at the same time and not for one another.
        let writes: [Box<dyn FnOnce() -> bool + Send>; 4] = [
            Box::new(|| is_busy(open().save_sealed_connector_secret("new-key", b"value"))),
            Box::new(|| is_busy(open().remove_sealed_connector_secrets_of("kept"))),
            Box::new(|| is_busy(open().save_pending_revocation(&pending("new")))),
            Box::new(|| is_busy(open().remove_pending_revocation("kept"))),
        ];
        let waiting: Vec<_> = writes.into_iter().map(|write| scope.spawn(write)).collect();
        for (n, write) in waiting.into_iter().enumerate() {
            assert!(write.join().unwrap(), "write {n} did not wait");
        }
    });
    drop(held);
    assert!(store.has_sealed_connector_secret("kept-key").unwrap());
    assert!(!store.has_sealed_connector_secret("new-key").unwrap());
    let left = store.list_pending_revocations().unwrap();
    assert_eq!(
        left.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
        ["kept"]
    );
    assert!(store.remove_pending_revocation("kept").unwrap());
    assert_eq!(store.remove_sealed_connector_secrets_of("kept").unwrap(), 1);
}

fn is_busy<T>(result: Result<T, StoreError>) -> bool {
    result.is_err_and(|error| error.is_busy())
}

use std::sync::Arc;

use serde_json::json;

use super::super::AppStore;
use super::super::tests::{SHA_A, SHA_B, source, store};
use super::*;

fn bridge_manifest(url: &str) -> String {
    json!({
        "schemaVersion": 1, "id": "app", "slug": "app", "name": "app", "level": 1,
        "runtime": {"remoteMcp": {"url": url, "auth": "bearer_secret"}},
        "secrets": [
            {"slot": "token", "target": "remote_mcp_bearer"}, {"slot": "key", "target": "webhook_hmac"}
        ],
        "webhooks": [{"id": "in", "secretSlot": "key"}],
        "permissions": {"network": true}
    })
    .to_string()
}

fn bridge_to(url: &str) -> GoatAppBridge {
    let bridge = json!({"remoteMcp": {"url": url, "auth": "bearer_secret"}});
    serde_json::from_value(bridge).unwrap()
}

/// The owner binds a secret for the place they see. Neither another address, nor an update, nor an older GOAT that
/// updates the app without knowing the settings takes it elsewhere.
#[test]
fn a_bearer_stays_with_the_origin_it_was_bound_for() {
    let (dir, store) = store();
    let (one, two) = ("https://one.example.com/mcp", "https://two.example.com/mcp");
    store
        .install(&bridge_manifest(one), &source(SHA_A), &[])
        .unwrap();
    let bind = |app: &mut AppRecord| {
        app.bind_secret("token", Some("bridge-token".into()))?;
        app.bind_secret("key", Some("bridge-key".into()))
    };
    let app = store.configure("app", bind).unwrap();
    assert_eq!(app.vault_key("token"), Some("bridge-token"));
    assert_eq!(
        app.server(),
        None,
        "nothing is reached before the owner says so"
    );
    assert_eq!(app.info().not_granted, ["network"]);
    assert!(
        store
            .configure("app", |app| app.bind_secret("other", None))
            .is_err()
    );

    // The author moves the server. The network and the secret stay behind.
    let set = |url: &'static str| move |app: &mut AppRecord| app.set_bridge(bridge_to(url));
    let allow = |app: &mut AppRecord| {
        app.permissions.network = true;
        let rows = json!([{"id": "ann", "title": "Ann"}]);
        app.show_rows(app.bundle_id.clone(), serde_json::from_value(rows).unwrap());
        Ok(())
    };
    store.configure("app", allow).unwrap();
    // An older GOAT knows only the manifest. Neither the secret nor the rows go to what it puts there.
    let by_older = |url: &str| {
        let manifest = [bridge_manifest(url)];
        let update = "UPDATE apps SET manifest = ?1";
        store.db().execute(update, manifest).unwrap();
        store.get("app").unwrap()
    };
    let app = by_older(two);
    assert_eq!(app.server().unwrap().url, two);
    assert_eq!((app.vault_key("token"), app.sidebar_items()), (None, None));
    assert!(by_older(one).sidebar_items().is_some());
    let moved = (store.update(&bridge_manifest(two), &source(SHA_B), &[])).unwrap();
    assert_eq!((moved.server(), moved.vault_key("token")), (None, None));
    assert_eq!(moved.vault_key("key"), Some("bridge-key"));
    let back = store.configure("app", set(one)).unwrap();
    assert_eq!(back.server().unwrap().url, one);
    assert_eq!(back.vault_key("token"), Some("bridge-token"));
    // The owner's own address outlives an update, and the window reads it in the manifest.
    let updated = (store.update(&bridge_manifest(two), &source(SHA_A), &[])).unwrap();
    let info = json!(updated.info());
    assert_eq!(info["manifest"]["runtime"]["remoteMcp"]["url"], one);
    assert_eq!(
        info["manifest"]["network"]["allowlist"],
        json!(["https://one.example.com"])
    );
    assert_eq!(
        info["secretBindings"],
        json!({"token": "bridge-token", "key": "bridge-key"})
    );
    assert!(updated.manifest_text.contains(two));

    // A store of the older GOAT: the same file, without the table.
    store.db().execute_batch("DROP TABLE app_settings").unwrap();
    drop(store);
    let store = AppStore::open(dir.path(), Arc::new(|| 7)).unwrap();
    let app = store.get("app").unwrap();
    assert_eq!(
        (app.vault_key("key"), app.settings.clone()),
        (None, AppSettings::default())
    );
    // Bound before there is a server: the first address the owner names gets it, the next one does not.
    let unset = GoatAppBridge::default();
    store.configure("app", |app| app.set_bridge(unset)).unwrap();
    let bound = store.configure("app", bind).unwrap();
    assert!(!bound.permissions.network);
    let here = "http://127.0.0.1:4000/mcp";
    let first = store.configure("app", set(here)).unwrap();
    assert_eq!(first.vault_key("token"), Some("bridge-token"));
    let second = store.configure("app", set(two)).unwrap();
    assert_eq!(second.vault_key("token"), None);
    store.uninstall("app").unwrap();
    let left = store
        .db()
        .query_row("SELECT count(*) FROM app_settings", [], |row| row.get(0));
    assert_eq!(left, Ok(0));

    // Bound while the app had no server. An update brings one, and the owner reads "unbound" beside it. Saving that
    // address does not bring the secret back.
    let mut without: serde_json::Value = serde_json::from_str(&bridge_manifest(one)).unwrap();
    without["runtime"] = json!({});
    let without = without.to_string();
    store.install(&without, &source(SHA_A), &[]).unwrap();
    store.configure("app", bind).unwrap();
    let brought = (store.update(&bridge_manifest(one), &source(SHA_B), &[])).unwrap();
    assert_eq!(brought.vault_key("token"), None);
    let saved = store.configure("app", set(one)).unwrap();
    assert_eq!(saved.vault_key("token"), None);
    assert_eq!(saved.vault_key("key"), Some("bridge-key"));
}

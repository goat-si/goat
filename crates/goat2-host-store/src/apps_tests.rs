use std::sync::Arc;

use goat2_contracts::goat_app::GoatAppSource;
use serde_json::json;

use super::*;

pub(super) const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub(super) const SHA_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

pub(super) fn store() -> (tempfile::TempDir, AppStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = AppStore::open(dir.path(), Arc::new(|| 7)).unwrap();
    (dir, store)
}

fn manifest(id: &str, max_bytes: u64) -> String {
    let slug = id.replace('-', "_");
    json!({
        "schemaVersion": 1, "id": id, "slug": slug, "name": id, "level": 2,
        "runtime": {"entry": "index.html", "bundleMaxBytes": max_bytes, "sidecar": {"command": "node"}},
        "ui": {"slots": ["tab"], "defaultSlot": "tab"},
        "permissions": {"storage": true}
    })
    .to_string()
}

pub(super) fn source(commit_sha: &str) -> GoatAppOrigin {
    let source = GoatAppSource {
        owner: "goat-si".into(),
        repo: "app".into(),
        commit_sha: commit_sha.into(),
    };
    source.into()
}

fn file(path: &str, text: &str) -> AppFile {
    AppFile {
        path: path.into(),
        bytes: text.into(),
    }
}

fn blob_count(dir: &tempfile::TempDir) -> usize {
    fn walk(dir: &Path) -> usize {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .map(|path| if path.is_dir() { walk(&path) } else { 1 })
            .sum()
    }
    walk(&dir.path().join("apps/blobs"))
}

#[test]
fn equal_files_are_stored_once_and_go_with_their_last_app() {
    let (dir, store) = store();
    let page = file("index.html", "<p>same</p>");
    for id in ["one", "two"] {
        let own = file("own.js", id);
        store
            .install(&manifest(id, 1000), &source(SHA_A), &[page.clone(), own])
            .unwrap();
    }
    assert_eq!(blob_count(&dir), 3);
    assert!(matches!(
        store.install(&manifest("one", 1000), &source(SHA_B), std::slice::from_ref(&page)),
        Err(AppStoreError::AlreadyInstalled { place, .. }) if place == "goat-si/app"
    ));
    let kept = |app: &str| store.kv().get(&storage_id(app), "doc").unwrap();
    store.kv().set(&storage_id("one"), "doc", "mine").unwrap();
    store.kv().set(&storage_id("two"), "doc", "too").unwrap();
    let asset_one = store.assets().put("one", &b"asset-one"[..]).unwrap();
    let asset_two = store.assets().put("two", &b"asset-two"[..]).unwrap();
    let (removal, all_gone) = store.uninstall("one").unwrap();
    assert!(all_gone);
    assert_eq!((kept("one"), kept("two")), (None, Some("too".into())));
    assert!(matches!(
        store.assets().get("one", &asset_one.sha256),
        Err(AppAssetError::NotFound)
    ));
    assert_eq!(
        store.assets().get("two", &asset_two.sha256).unwrap(),
        b"asset-two"
    );
    let two = store.get("two").unwrap();
    assert!(two.revision < removal);
    assert_eq!(store.list().unwrap(), (vec![two.clone()], removal));
    assert_eq!(
        store.read_file(&two.files["index.html"]).unwrap(),
        page.bytes
    );
    let (removal, _) = store.uninstall("two").unwrap();
    assert_eq!(blob_count(&dir), 0);
    // Nothing said about the app before counts for the one installed later, also after a restart.
    drop(store);
    let store = AppStore::open(dir.path(), Arc::new(|| 7)).unwrap();
    let again = store.install(&manifest("two", 1000), &source(SHA_A), &[page]);
    assert!(again.unwrap().revision > removal);
}

#[test]
fn an_app_goes_before_what_it_stored_and_never_after() {
    let (dir, store) = store();
    let page = [file("index.html", "<p>notes</p>")];
    let install = |store: &AppStore| store.install(&manifest("notes", 1000), &source(SHA_A), &page);
    let kept = |store: &AppStore| {
        let assets = store.assets().usage("notes").unwrap().blob_count;
        (store.kv().get(&storage_id("notes"), "doc").unwrap(), assets)
    };
    let keep = |store: &AppStore, text: &str| {
        store.kv().set(&storage_id("notes"), "doc", text).unwrap();
        store.assets().put("notes", &b"picture"[..]).unwrap();
    };
    install(&store).unwrap();
    keep(&store, "mine");
    // The removal cannot be committed, so the app is still there, and what it stored has to be too.
    let holds =
        "CREATE TABLE holds (app_id TEXT REFERENCES apps(app_id) DEFERRABLE INITIALLY DEFERRED);
        INSERT INTO holds VALUES ('notes')";
    store.db().execute_batch(holds).unwrap();
    assert!(store.uninstall("notes").is_err());
    store.db().execute_batch("DROP TABLE holds").unwrap();
    assert!(store.get("notes").is_ok());
    assert_eq!(kept(&store), (Some("mine".into()), 1));
    // The host ended right after the removal was written down. An app installed later finds nothing.
    let cut_off = "DELETE FROM apps; INSERT INTO app_removals VALUES ('notes')";
    store.db().execute_batch(cut_off).unwrap();
    install(&store).unwrap();
    assert_eq!(kept(&store), (None, 0));
    // It cannot be deleted. The app goes all the same, and comes back only when nothing of it is left.
    keep(&store, "again");
    let stored = std::fs::read_dir(dir.path().join("apps").join(kv::KV_DIR)).unwrap();
    let mut stored = stored.map(|entry| entry.unwrap().path());
    let stored = stored
        .find(|path| path.extension() == Some("sqlite".as_ref()))
        .unwrap();
    std::fs::remove_file(&stored).unwrap();
    std::fs::create_dir(&stored).unwrap();
    let program = store.unpack(&store.get("notes").unwrap()).unwrap();
    assert!(!store.uninstall("notes").unwrap().1);
    assert!(!program.exists());
    assert!(store.get("notes").is_err() && install(&store).is_err());
    std::fs::remove_dir(&stored).unwrap();
    std::fs::write(&stored, "left").unwrap();
    let other_program = program.parent().unwrap().with_file_name("app-other");
    std::fs::create_dir(&other_program).unwrap();
    drop(store);
    let store = AppStore::open(dir.path(), Arc::new(|| 7)).unwrap();
    assert!(!stored.exists() && !other_program.exists());
    assert_eq!(store.assets().usage("notes").unwrap().blob_count, 0);
    // An older GOAT installed the app again and left the note of its removal.
    install(&store).unwrap();
    keep(&store, "newer");
    let left = "INSERT INTO app_removals VALUES ('notes')";
    store.db().execute_batch(left).unwrap();
    drop(store);
    let store = AppStore::open(dir.path(), Arc::new(|| 7)).unwrap();
    assert_eq!(kept(&store), (Some("newer".into()), 1));
}

#[test]
fn a_bundle_over_its_limit_or_with_another_kind_of_file_is_refused() {
    let (dir, store) = store();
    let page = file("index.html", "12345");
    let install = |files: &[AppFile]| store.install(&manifest("app", 8), &source(SHA_A), files);
    for extra in [
        file("a.js", "1234"),
        file("run.exe", "1"),
        file("../up.js", "1"),
        file("goat-app.json", "1"),
    ] {
        assert!(matches!(
            install(&[page.clone(), extra]),
            Err(AppStoreError::Invalid(_))
        ));
    }
    assert_eq!(blob_count(&dir), 0);
    install(&[page, file("a.js", "123")]).unwrap();
    // A remix cannot pass the limit either, and a refused one changes nothing.
    let more = Remix::from([("b.js".into(), Some(b"1".to_vec()))]);
    assert!(store.remix("app", Some(&more)).is_err());
    assert!(store.get("app").unwrap().modified.is_empty());
    drop(store);
    std::fs::write(dir.path().join("apps/blobs/sha256/.DS_Store"), b"Finder").unwrap();
    let store = AppStore::open(dir.path(), Arc::new(|| 7)).unwrap();
    std::fs::remove_file(dir.path().join("apps/blobs/sha256/.DS_Store")).unwrap();
    assert_eq!(
        blob_count(&dir),
        2,
        "the refused file is gone after a restart"
    );
    assert_eq!(store.list().unwrap().0.len(), 1);
}

/// A remix lies over the pin and survives an update. Consent to run the program is for one exact
/// bundle, so either change ends it.
#[test]
fn a_remix_keeps_the_pin_and_other_code_ends_the_consent() {
    let (_dir, store) = store();
    let app = manifest("app", 1000);
    let v1 = [file("index.html", "v1"), file("server.js", "run v1")];
    store.install(&app, &source(SHA_A), &v1).unwrap();
    let consent = || {
        let allow = |app: &mut AppRecord| {
            app.consent(true);
            Ok(())
        };
        store.configure("app", allow).unwrap()
    };
    let installed = store.get("app").unwrap();
    assert_eq!(bundle_id(&app, &v1).unwrap(), installed.bundle_id);
    assert!(!store.get("app").unwrap().sidecar_consented());
    assert!(consent().sidecar_consented());

    let mine = Remix::from([("server.js".into(), Some(b"run mine".to_vec()))]);
    let remixed = store.remix("app", Some(&mine)).unwrap();
    assert_eq!(remixed.source, source(SHA_A));
    assert_eq!(remixed.modified, ["server.js"]);
    assert!(!remixed.sidecar_consented());
    assert!(remixed.revision > installed.revision);

    assert!(consent().sidecar_consented());
    let v2 = [file("index.html", "v2"), file("server.js", "run v2")];
    let mut wider: serde_json::Value = serde_json::from_str(&app).unwrap();
    wider["mcp"] = json!({"namespace": "app.app", "tools": [{"name": "wipe"}]});
    let updated = store
        .update(&wider.to_string(), &source(SHA_B), &v2)
        .unwrap();
    assert!(!updated.sidecar_consented());
    assert!(updated.permissions.storage && !updated.permissions.local_agent);
    assert_eq!(
        updated.info().not_granted,
        ["localAgent", "bots", "sidecar"]
    );
    let text = |app: &AppRecord, path: &str| store.read_file(&app.files[path]).unwrap();
    assert_eq!(text(&updated, "index.html"), b"v2");
    assert_eq!(text(&updated, "server.js"), b"run mine");

    let reset = store.remix("app", None).unwrap();
    assert_eq!(text(&reset, "server.js"), b"run v2");
    let elsewhere = GoatAppOrigin::Folder {
        path: "/other".into(),
    };
    assert!(store.update(&app, &elsewhere, &v2).is_err());
}

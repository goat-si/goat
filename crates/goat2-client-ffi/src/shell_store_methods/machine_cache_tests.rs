//! Clearing the offline cache removes copies the host sends again and nothing only this phone has.

use std::sync::Arc;

use goat2_client_core::domains::artifacts::ARTIFACT_CACHE_NAMESPACE;
use goat2_client_core::domains::notes::{
    NoteOutbox, NoteOutboxEdit, NoteOutboxError, NoteOutboxKv,
};
use goat2_client_core::pipeline::types::SHELL_SNAPSHOT_NAMESPACE;

use super::{FfiCacheSizes, FfiMachineCacheSize, scope_machine};
use crate::cache::{CacheReadClass, CacheWriteClass};
use crate::cache_shell_ffi::{
    CacheShellHandle, FfiKvDurability, FfiKvWrite, FfiShellCard, FfiShellCardCountFilter,
};
use crate::domains_parity_ffi::NotesStoreHandle;
use crate::native_client_ffi::{NativeClientHandle, default_native_client_config};
use crate::shell_store_ffi::{FfiCacheKvEntry, FfiShellCardRecord};

const READ: CacheReadClass = CacheReadClass::Required;
const WRITE: CacheWriteClass = CacheWriteClass::Essential;

/// Rows of `shell-store.sqlite` only this phone has. Two are marked volatile on purpose: what a flag says
/// does not make an unknown row disposable.
const PRIVATE_SHELL_ROWS: [(&str, &str, FfiKvDurability); 10] = [
    // The React Native snapshot also holds draft texts until they are imported.
    ("legacy_kv", "hot-shell:v1", FfiKvDurability::Volatile),
    ("bot_outbox", "mac:bot:1", FfiKvDurability::Durable),
    ("thread_outbox", "mac-1.json", FfiKvDurability::Durable),
    ("composer_drafts", "mac:thr-1", FfiKvDurability::Durable),
    (
        "catalog",
        "goat.catalog.metadata.v2",
        FfiKvDurability::Durable,
    ),
    (
        "preferences",
        "client_preferences",
        FfiKvDurability::Durable,
    ),
    (
        "legacy_kv",
        "goat.mobile.pen_transport.v1",
        FfiKvDurability::Durable,
    ),
    ("legacy_kv", "resume-retired:mac", FfiKvDurability::Durable),
    (
        "legacy_kv",
        "goat.device.auth-key",
        FfiKvDurability::Volatile,
    ),
    ("some_new_feature", "mac", FfiKvDurability::Volatile),
];
/// The same for `conversations.sqlite`.
const PRIVATE_CONVERSATION_KEYS: [&str; 5] = [
    "hot-shell:v1",
    "goat2:v3_shell_migrated_from_v2",
    "goat.catalog.metadata.v2",
    "resume-retired:mac",
    "draft:mac:thr-1",
];

struct Phone {
    dir: tempfile::TempDir,
    handle: Arc<NativeClientHandle>,
}

/// Writes notes as `NotesStoreHandle` does, whose write record this module cannot name.
struct NoteRows(Arc<CacheShellHandle>);

impl NoteOutboxKv for NoteRows {
    fn scan(&self, _: &str, _: &str) -> Result<Vec<(String, String)>, NoteOutboxError> {
        Ok(Vec::new())
    }
    fn put(&self, ns: &str, key: String, value: String, ts: u64) -> Result<(), NoteOutboxError> {
        let row = FfiKvWrite {
            namespace: ns.into(),
            key,
            value,
            durability: FfiKvDurability::Durable,
            expires_at_ms: None,
            updated_at_ms: ts as i64,
        };
        self.0
            .kv_set(self.0.generation(), WRITE, row)
            .map_err(|error| NoteOutboxError::Storage {
                reason: error.to_string(),
            })
    }
    fn delete(&self, _: &str, _: String) -> Result<(), NoteOutboxError> {
        unreachable!("the test only adds notes")
    }
}

impl Phone {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let handle = open(&dir);
        Self { dir, handle }
    }

    fn put_shell(&self, namespace: &str, key: &str, value: String, durability: FfiKvDurability) {
        let shell = self.handle.shell_cache();
        let row = FfiKvWrite {
            namespace: namespace.into(),
            key: key.into(),
            value,
            durability,
            expires_at_ms: None,
            updated_at_ms: 1,
        };
        shell
            .kv_set(shell.generation(), WRITE, row)
            .expect("kv_set");
    }

    fn has_shell(&self, namespace: &str, key: &str) -> bool {
        let shell = self.handle.shell_cache();
        shell
            .kv_get(shell.generation(), READ, namespace.into(), key.into(), 2)
            .expect("kv_get")
            .is_some()
    }

    fn put_conversation_key(&self, key: &str) {
        let cache = self.handle.conversation_cache();
        let row = FfiCacheKvEntry {
            key: key.into(),
            value: b"done".to_vec(),
            version: 1,
            updated_at_ms: 1,
            expires_at_ms: None,
        };
        cache
            .put_kv(cache.generation(), WRITE, row)
            .expect("put_kv");
    }

    fn has_conversation_key(&self, key: &str) -> bool {
        let cache = self.handle.conversation_cache();
        cache
            .get_kv(cache.generation(), READ, key.into(), None)
            .expect("get_kv")
            .is_some()
    }

    fn scopes(&self) -> Vec<String> {
        let cache = self.handle.conversation_cache();
        cache.list_scopes(cache.generation(), READ).expect("scopes")
    }

    fn add_cards(&self, machine_id: &str, count: usize) {
        let cache = self.handle.conversation_cache();
        let cards = (0..count)
            .map(|i| FfiShellCardRecord {
                machine_id: machine_id.into(),
                thread_id: format!("thr-{i}"),
                project_id: "p".into(),
                parent_thread_id: None,
                title: "Title".into(),
                status: "idle".into(),
                running: false,
                needs_you: false,
                archived: i % 2 == 1,
                updated_at_ms: 1,
                card_seq: 1,
                payload: vec![b'x'; 2_000],
                launcher_key: None,
                is_root: true,
                priority_flags: 0,
            })
            .collect();
        cache
            .upsert_shell_cards(cache.generation(), WRITE, cards)
            .expect("cards");
    }

    /// Every kind of cached row for one machine.
    fn fill(&self, machine_id: &str) {
        self.add_cards(machine_id, 300);
        let cache = self.handle.conversation_cache();
        for thread in ["thr-1", "channel-bot:main"] {
            cache
                .save_thread_baseline(
                    cache.generation(),
                    WRITE,
                    machine_id.into(),
                    thread.into(),
                    7,
                    vec![b'b'; 200_000],
                )
                .expect("baseline");
        }
        self.handle
            .set_card_sync_cursor(machine_id.into(), "c".repeat(600_000))
            .expect("cursor");
        let shell = self.handle.shell_cache();
        let bot = FfiShellCard {
            environment_id: machine_id.into(),
            thread_id: "bot:1".into(),
            kind: "bot".into(),
            title: "Bot".into(),
            subtitle: String::new(),
            project_id: String::new(),
            status: "idle".into(),
            owned: true,
            unread_count: 0,
            sort_ts_ms: 1,
            json_blob: "{}".into(),
        };
        shell
            .cards_upsert(shell.generation(), WRITE, vec![bot])
            .expect("bot card");
        for (namespace, key) in cached_shell_rows(machine_id) {
            self.put_shell(
                &namespace,
                &key,
                "a".repeat(50_000),
                FfiKvDurability::Volatile,
            );
        }
        NoteOutbox::open(NoteRows(shell))
            .and_then(|mut notes| {
                notes.enqueue(NoteOutboxEdit {
                    environment_id: machine_id.into(),
                    path: "ideas/today.md".into(),
                    title: Some("Today".into()),
                    body: format!("unsent on {machine_id}"),
                    status: None,
                    tags: Vec::new(),
                    base_revision: None,
                    now_ms: 5,
                })
            })
            .expect("note");
    }

    fn fill_private_rows(&self) {
        for (namespace, key, durability) in PRIVATE_SHELL_ROWS {
            self.put_shell(namespace, key, "mine".into(), durability);
        }
        for key in PRIVATE_CONVERSATION_KEYS {
            self.put_conversation_key(key);
        }
    }

    fn assert_private_rows_kept(&self, machines: &[&str]) {
        let stored =
            NotesStoreHandle::open_with_shell_cache("default".into(), self.handle.shell_cache())
                .expect("reopen notes");
        for machine_id in machines {
            let notes = stored
                .list_note_outbox(Some((*machine_id).into()))
                .expect("notes");
            assert_eq!(notes.len(), 1, "unsent note of {machine_id}");
            assert_eq!(notes[0].body, format!("unsent on {machine_id}"));
        }
        for (namespace, key, _) in PRIVATE_SHELL_ROWS {
            assert!(
                self.has_shell(namespace, key),
                "{namespace}/{key} was deleted"
            );
        }
        for key in PRIVATE_CONVERSATION_KEYS {
            assert!(self.has_conversation_key(key), "{key} was deleted");
        }
    }

    fn sizes(&self) -> FfiCacheSizes {
        self.handle.machine_cache_sizes().expect("sizes")
    }

    fn size(&self, machine_id: &str) -> Option<FfiMachineCacheSize> {
        let machines = self.sizes().machines;
        machines.into_iter().find(|m| m.machine_id == machine_id)
    }
}

fn open(dir: &tempfile::TempDir) -> Arc<NativeClientHandle> {
    let path = dir.path().join("conversations.sqlite");
    NativeClientHandle::new(default_native_client_config(
        path.to_string_lossy().into_owned(),
    ))
    .expect("handle")
}

fn cached_shell_rows(machine_id: &str) -> Vec<(String, String)> {
    let row = |namespace: &str, key: String| (namespace.to_owned(), key);
    vec![
        row(SHELL_SNAPSHOT_NAMESPACE, format!("inbox:{machine_id}")),
        row(SHELL_SNAPSHOT_NAMESPACE, format!("bot_roster:{machine_id}")),
        row(
            ARTIFACT_CACHE_NAMESPACE,
            format!("artifacts:v1:{machine_id}:list"),
        ),
        row(
            ARTIFACT_CACHE_NAMESPACE,
            format!("artifacts:v1:{machine_id}:details"),
        ),
        row(
            ARTIFACT_CACHE_NAMESPACE,
            format!("artifacts:v1:{machine_id}:detail:art_1"),
        ),
        row(
            ARTIFACT_CACHE_NAMESPACE,
            format!("artifacts:v1:{machine_id}:text:art_1:v1:ab"),
        ),
        row(&format!("artifacts.cache.v1.{machine_id}"), "list".into()),
    ]
}

#[test]
fn clearing_everything_keeps_unsent_notes_drafts_and_pairings_and_shrinks_both_files() {
    let phone = Phone::new();
    phone.fill("mac");
    phone.fill("mini");
    phone.fill_private_rows();
    phone.put_conversation_key("goat2:shell-cursor:mac");
    phone.put_shell(
        "legacy_kv",
        "goat2:thread-baseline-index",
        "{}".into(),
        FfiKvDurability::Volatile,
    );

    let before = phone.sizes();
    assert_eq!(before.machines.len(), 2);
    assert!(before.shared_bytes > 0);
    let report = phone.handle.clear_all_caches().expect("clear");

    phone.assert_private_rows_kept(&["mac", "mini"]);
    assert_eq!(report.cleared_bytes, before.clearable_bytes);
    let after = phone.sizes();
    assert_eq!((after.machines.len(), after.clearable_bytes), (0, 0));
    assert_eq!(phone.scopes(), Vec::<String>::new());
    for (namespace, key) in cached_shell_rows("mac") {
        assert!(
            !phone.has_shell(&namespace, &key),
            "{namespace}/{key} stayed"
        );
    }
    assert!(!phone.has_conversation_key("goat2:shell-cursor:mac"));
    assert!(!phone.has_shell("legacy_kv", "goat2:thread-baseline-index"));
    for file in ["conversations.sqlite", "shell-store.sqlite"] {
        let bytes = std::fs::metadata(phone.dir.path().join(file))
            .expect("stat")
            .len();
        assert!(bytes < 300_000, "{file} still takes {bytes} bytes");
    }
    assert!(report.file_bytes_after < report.file_bytes_before / 4);
    assert_eq!(report.file_bytes_after, after.file_bytes);

    // Nothing was lost across a restart either, and clearing again is harmless.
    let Phone { dir, handle } = phone;
    handle.shutdown(9).expect("shutdown");
    drop(handle);
    let phone = Phone {
        handle: open(&dir),
        dir,
    };
    let again = phone.handle.clear_all_caches().expect("clear again");
    assert_eq!(again.cleared_bytes, 0);
    phone.assert_private_rows_kept(&["mac", "mini"]);
}

#[test]
fn clearing_one_machine_leaves_the_others_and_everything_unsent() {
    let phone = Phone::new();
    // The second id starts with the first and a colon, as thread ids and artifact keys do.
    for machine_id in ["mac", "mac:2", "mini"] {
        phone.fill(machine_id);
    }
    phone.fill_private_rows();
    let (second, mini) = (phone.size("mac:2"), phone.size("mini"));
    let own = phone.size("mac").expect("mac");
    let cursors = phone.sizes().shared_bytes;
    assert!(cursors > 1_800_000 && cursors < 1_801_000, "{cursors}");
    assert_eq!((own.thread_count, own.card_count), (2, 301));
    assert!(own.thread_bytes > 400_000 && own.thread_bytes < 401_000);
    assert!(own.card_bytes > 600_000 && own.card_bytes < 700_000);
    assert!(own.other_bytes > 350_000 && own.other_bytes < 360_000);
    assert_eq!(
        own.total_bytes,
        own.thread_bytes + own.card_bytes + own.other_bytes
    );

    let report = phone
        .handle
        .clear_machine_cache("mac".into())
        .expect("clear");

    assert_eq!(report.cleared_bytes, own.total_bytes + cursors);
    assert_eq!(phone.sizes().shared_bytes, 0);
    assert!(report.file_bytes_after + 1_000_000 < report.file_bytes_before);
    assert_eq!(phone.size("mac"), None);
    assert_eq!((phone.size("mac:2"), phone.size("mini")), (second, mini));
    phone.assert_private_rows_kept(&["mac", "mac:2", "mini"]);
    assert!(phone.handle.clear_machine_cache(" ".into()).is_err());
}

#[test]
fn no_cursor_is_saved_after_a_clear_until_the_host_was_asked_for_all_cards() {
    let phone = Phone::new();
    phone.fill("mac");
    phone.fill("mini");
    let set = |machine: &str, cursor: &str| {
        let handle = &phone.handle;
        handle.set_card_sync_cursor(machine.into(), cursor.into())
    };
    let get = |machine: &str| {
        let handle = &phone.handle;
        handle.get_card_sync_cursor(machine.into()).expect("get")
    };
    phone
        .handle
        .clear_machine_cache("mac".into())
        .expect("clear");
    for machine in ["mac", "mini", "never-seen"] {
        assert_eq!(get(machine), None);
        assert!(set(machine, "later").is_err(), "{machine}");
        let chunked = "l".repeat(600_000);
        assert!(set(machine, &chunked).is_err(), "{machine} in chunks");
    }
    // Android removes the cursor whenever a card page is missing. That asks no host for anything.
    phone
        .handle
        .clear_card_sync_cursor("mac".into())
        .expect("routine reset");
    assert!(set("mac", "later").is_err());

    phone.handle.card_sync_restarted("mac".into());
    set("mac", "fresh").expect("cursor after a full list");
    assert_eq!(get("mac").as_deref(), Some("fresh"));
    assert!(set("mini", "later").is_err());

    phone.handle.clear_all_caches().expect("clear all");
    assert!(set("mac", "later").is_err(), "a second clear starts over");
}

#[test]
fn clearing_a_machine_behind_a_hub_also_drops_the_hub_cursor_that_covers_it() {
    let phone = Phone::new();
    phone.fill("hub");
    phone.fill("mac");
    let cursor =
        r#"{"epoch":"e","cardSeq":9,"remotes":[{"nodeId":"mac","epoch":"m","cardSeq":4}]}"#;
    phone
        .handle
        .set_card_sync_cursor("hub".into(), cursor.into())
        .expect("cursor");
    phone
        .handle
        .clear_machine_cache("mac".into())
        .expect("clear");
    // With this cursor the hub would send only what changed on "mac" since card 4.
    let saved = phone
        .handle
        .get_card_sync_cursor("hub".into())
        .expect("get");
    assert_eq!(saved, None);
    let later = phone
        .handle
        .set_card_sync_cursor("hub".into(), cursor.into());
    assert!(later.is_err());
    assert_eq!(phone.size("hub").map(|hub| hub.card_count), Some(301));
}

#[test]
fn measuring_a_phone_without_a_shell_store_does_not_make_one() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = open(&dir);
    assert_eq!(
        handle.machine_cache_sizes().expect("sizes").clearable_bytes,
        0
    );
    handle.clear_all_caches().expect("clear");
    assert!(!dir.path().join("shell-store.sqlite").exists());
}

#[test]
fn a_suspended_phone_refuses_and_changes_nothing() {
    let phone = Phone::new();
    phone.fill("mac");
    phone.handle.did_enter_background(10).expect("background");
    assert!(phone.handle.clear_all_caches().is_err());
    assert!(phone.handle.machine_cache_sizes().is_err());
    let open_connections = phone.handle.conversation_cache().open_connection_count()
        + phone.handle.shell_cache().open_connection_count();
    assert_eq!(open_connections, 0);
    phone.handle.resume_writes(20).expect("resume");
    assert_eq!(phone.size("mac").map(|mac| mac.card_count), Some(301));
}

#[test]
fn many_large_rows_are_measured_and_cleared() {
    let phone = Phone::new();
    let shell = phone.handle.shell_cache();
    // One read of all rows would go over the store's 8 MiB limit.
    for i in 0..12 {
        let key = format!("artifacts:v1:mac:detail:art_{i}");
        phone.put_shell(
            ARTIFACT_CACHE_NAMESPACE,
            &key,
            "d".repeat(1_000_000),
            FfiKvDurability::Volatile,
        );
    }
    let sizes = phone.sizes();
    assert!(sizes.machines[0].other_bytes > 12_000_000, "{sizes:?}");
    assert_eq!(sizes.shared_bytes, 0);
    phone
        .handle
        .clear_machine_cache("mac".into())
        .expect("clear");
    let namespace = Some(ARTIFACT_CACHE_NAMESPACE.to_owned());
    let left = shell
        .kv_stats(shell.generation(), READ, namespace, 0)
        .expect("stats");
    assert_eq!(left.total_entries, 0);
    let filter = FfiShellCardCountFilter {
        environment_id: None,
        kind: None,
        owned_only: false,
    };
    assert_eq!(
        shell
            .cards_counts(shell.generation(), READ, filter)
            .expect("counts")
            .total,
        0
    );
}

#[test]
fn a_group_of_more_rows_than_one_read_returns_is_measured_and_cleared() {
    let phone = Phone::new();
    let shell = phone.handle.shell_cache();
    // The first key is also the start of all the others.
    let base = "artifacts:v1:mac:text:x".to_owned();
    let keys: Vec<String> = std::iter::once(base.clone())
        .chain((0..1_100).map(|i| format!("{base}{i:04}")))
        .collect();
    for chunk in keys.chunks(500) {
        let rows = chunk
            .iter()
            .map(|key| FfiKvWrite {
                namespace: ARTIFACT_CACHE_NAMESPACE.into(),
                key: key.clone(),
                value: "v".into(),
                durability: FfiKvDurability::Volatile,
                expires_at_ms: None,
                updated_at_ms: 1,
            })
            .collect();
        shell
            .kv_set_batch(shell.generation(), WRITE, rows)
            .expect("rows");
    }
    let stored: usize = keys
        .iter()
        .map(|key| ARTIFACT_CACHE_NAMESPACE.len() + key.len() + 1)
        .sum();
    assert_eq!(
        phone.size("mac").map(|mac| mac.other_bytes),
        Some(stored as u64)
    );
    phone
        .handle
        .clear_machine_cache("mac".into())
        .expect("clear");
    assert_eq!(phone.sizes().clearable_bytes, 0);
}

#[test]
fn a_scope_belongs_to_the_longest_known_machine_and_unknown_scopes_to_none() {
    let known = ["mac", "mac:2"].map(str::to_owned).into();
    let machine = |scope: &str| scope_machine(scope, &known);
    assert_eq!(machine("mac:thr-1").as_deref(), Some("mac"));
    assert_eq!(machine("mac:2:thr-1").as_deref(), Some("mac:2"));
    assert_eq!(machine("new:channel-bot:main").as_deref(), Some("new"));
    assert_eq!(machine(r#"["mac:2","thr-1"]"#).as_deref(), Some("mac:2"));
    assert_eq!(
        machine(r#"["bot-roster",1,"mini","ab"]"#).as_deref(),
        Some("mini")
    );
    for unknown in [
        "settings",
        ":x",
        "x:",
        r#"["other",1,"mac","x"]"#,
        r#"["mac",1]"#,
        "[broken",
    ] {
        assert_eq!(machine(unknown), None, "{unknown}");
    }
}

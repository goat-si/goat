//! The offline copy behind [`PersistentArtifactStore`].

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use serde_json::{Value, json};

use super::*;

const ENV: &str = "env-mac";
const NOW: i64 = 1_000_000;

/// A key-value store that outlives the store on top of it and can refuse to work.
#[derive(Debug, Clone, Default)]
struct Disk {
    rows: Rc<RefCell<BTreeMap<String, (String, i64)>>>,
    down: Rc<Cell<bool>>,
}

impl Disk {
    fn check(&self) -> Result<(), ArtifactStoreError> {
        if self.down.get() {
            return Err(ArtifactStoreError::Persistence {
                reason: "paused".to_owned(),
            });
        }
        Ok(())
    }

    fn seed(&self, key: &str, value: &Value) {
        let row = (value.to_string(), i64::MAX);
        self.rows
            .borrow_mut()
            .insert(format!("artifacts:v1:{ENV}:{key}"), row);
    }

    fn count(&self, part: &str) -> usize {
        self.rows
            .borrow()
            .keys()
            .filter(|key| key.contains(part))
            .count()
    }
}

impl ArtifactCacheKv for Disk {
    fn get(&self, key: &str, now_ms: i64) -> Result<Option<String>, ArtifactStoreError> {
        self.check()?;
        let rows = self.rows.borrow();
        let live = rows.get(key).filter(|(_, expires)| *expires > now_ms);
        Ok(live.map(|(value, _)| value.clone()))
    }

    fn keys(&self, prefix: &str, limit: u32) -> Result<Vec<String>, ArtifactStoreError> {
        self.check()?;
        let rows = self.rows.borrow();
        let page = rows.iter().filter(|(key, _)| key.starts_with(prefix));
        let page: Vec<_> = page.take(limit as usize).collect();
        // The real store refuses a scan of more than 8 MiB.
        if page
            .iter()
            .map(|(_, (value, _))| value.len())
            .sum::<usize>()
            > 8 << 20
        {
            return Err(ArtifactStoreError::Persistence {
                reason: "scan too large".to_owned(),
            });
        }
        Ok(page.into_iter().map(|(key, _)| key.clone()).collect())
    }

    fn commit(&self, batch: ArtifactCacheBatch) -> Result<(), ArtifactStoreError> {
        self.check()?;
        let mut rows = self.rows.borrow_mut();
        for key in batch.deletes {
            rows.remove(&key);
        }
        for put in batch.puts {
            rows.insert(put.key, (put.value, put.expires_at_ms));
        }
        Ok(())
    }
}

type Store = PersistentArtifactStore<Disk>;

fn open(disk: &Disk) -> Store {
    PersistentArtifactStore::new(ArtifactCacheLimits::default(), Some(disk.clone())).expect("store")
}

fn id(n: usize) -> String {
    format!("art_{n:032x}")
}

fn record(n: usize, version: i32) -> ArtifactRecord {
    serde_json::from_value(json!({
        "artifactId": id(n), "title": format!("A{n}"), "kind": "markdown",
        "latestVersion": version, "latestVersionId": format!("artv_{version}"), "versionCount": version,
        "createdAtMs": 1, "updatedAtMs": 10
    }))
    .expect("record")
}

fn detail(n: usize, version: i32) -> ArtifactDetail {
    ArtifactDetail {
        artifact: record(n, version),
        versions: vec![],
    }
}

fn event(n: usize, version: i32, deleted: bool) -> String {
    json!({ "type": "artifact_changed", "artifact": record(n, version), "deleted": deleted })
        .to_string()
}

fn listed(store: &mut Store, now_ms: i64) -> Vec<String> {
    let read = store.read_list(ENV, now_ms);
    let records = read.value.unwrap_or_default();
    records.into_iter().map(|record| record.title).collect()
}

fn text(store: &mut Store, n: usize, now_ms: i64) -> (ArtifactCacheTier, Option<String>) {
    let read = store.read_text(ENV, &id(n), "artv_1", "sha", now_ms);
    (read.tier, read.value)
}

/// Artifacts 1 to 3 listed, with the detail and text of 1 and 2.
fn filled(disk: &Disk) -> Store {
    let mut store = open(disk);
    let records = vec![record(1, 1), record(2, 1), record(3, 1)];
    store
        .apply_list_snapshot(ENV, records, true, NOW)
        .expect("list");
    for n in [1, 2] {
        store
            .apply_detail_snapshot(ENV, detail(n, 1), NOW)
            .expect("detail");
        assert!(
            store
                .put_text(ENV, &id(n), "artv_1", "sha", format!("body {n}"), NOW)
                .expect("text")
        );
    }
    store
}

#[test]
fn a_restart_reads_through_to_the_stored_copy_until_it_expires() {
    use ArtifactCacheTier::{Memory, Miss, Persistent};
    let disk = Disk::default();
    filled(&disk);

    let mut store = open(&disk);
    let later = NOW + 5_000;
    let list = store.read_list(ENV, later);
    assert_eq!((list.tier, list.saved_at_ms), (Persistent, Some(NOW)));
    assert_eq!(list.value.map(|records| records.len()), Some(3));
    let first = store.read_detail(ENV, &id(1), later);
    assert_eq!(
        (first.tier, first.saved_at_ms, first.stale),
        (Persistent, Some(NOW), false)
    );
    assert_eq!(
        text(&mut store, 1, later),
        (Persistent, Some("body 1".to_owned()))
    );
    // Now in memory, with the time it was saved, and nothing was invalidated.
    let again = store.read_detail(ENV, &id(1), later);
    assert_eq!(
        (again.tier, again.saved_at_ms, again.epoch),
        (Memory, Some(NOW), 0)
    );
    assert_eq!(text(&mut store, 1, later).0, Memory);
    assert_eq!(store.read_detail(ENV, &id(3), later).tier, Miss);
    assert_eq!(store.read_list("env-other", later).tier, Miss);

    let mut expired = open(&disk);
    let end = NOW + ARTIFACT_CACHE_TTL_MS;
    assert_eq!(text(&mut expired, 1, end), (Miss, None));
    assert_eq!(expired.read_list(ENV, end).tier, Miss);
    assert_eq!(expired.status(ENV).failures, 0);
}

#[test]
fn rows_written_by_the_ios_and_react_native_caches_are_read() {
    let disk = Disk::default();
    let ios = |n: usize| {
        json!({ "artifactId": id(n), "title": format!("A{n}"), "kind": "markdown", "latestVersion": 1,
            "latestVersionId": "artv_1", "updatedAtMs": 1_700_000_000_123.456, "createdAtMs": 1_700_000_000_000.0,
            "starred": false, "pinnedCount": 1 })
    };
    disk.seed(
        "list",
        &json!({ "value": [ios(1), { "broken": true }], "savedAtMs": NOW }),
    );
    disk.seed("details", &json!([id(1), id(2)]));
    for n in [1, 2] {
        let version = json!({ "artifactId": id(n), "version": 1, "versionId": "artv_1", "contentSha256": "sha",
            "rawBytes": 3, "pinned": true, "change": "create", "createdAtMs": 1.5 });
        let value = json!({ "artifact": ios(n), "versions": [version] });
        disk.seed(
            &format!("detail:{}", id(n)),
            &json!({ "value": value, "savedAtMs": NOW }),
        );
    }
    let key = format!("artifacts:v1:{ENV}:text:{}:artv_1:sha", id(1));
    disk.seed("text-index", &json!({ "keys": [key] }));
    disk.seed(
        &key[format!("artifacts:v1:{ENV}:").len()..],
        &json!({ "value": "old", "savedAtMs": NOW }),
    );

    let mut store = open(&disk);
    // Artifact 2 was opened from a link and is in no list.
    assert_eq!(listed(&mut store, NOW), ["A1", "A2"]);
    let read = store.read_detail(ENV, &id(1), NOW).value.expect("detail");
    assert_eq!(read.artifact.updated_at_ms, 1_700_000_000_123);
    assert!(read.versions[0].pinned);
    assert_eq!(text(&mut store, 1, NOW).1.as_deref(), Some("old"));
}

#[test]
fn stored_details_and_texts_stay_inside_the_limits() {
    let disk = Disk::default();
    let mut store = open(&disk);
    for n in 0..ARTIFACT_CACHE_MAX_DETAILS + 3 {
        store
            .apply_detail_snapshot(ENV, detail(n, 1), NOW)
            .expect("detail");
    }
    assert_eq!(disk.count(":detail:"), ARTIFACT_CACHE_MAX_DETAILS);
    for n in 0..ARTIFACT_CACHE_MAX_TEXTS {
        store
            .put_text(ENV, &id(n), "artv_1", "sha", "x".to_owned(), NOW)
            .expect("text");
    }
    // Reading 0 from the store makes it newer than 1, so 1 goes first.
    let mut store = open(&disk);
    assert!(text(&mut store, 0, NOW).1.is_some());
    store
        .put_text(ENV, &id(20), "artv_1", "sha", "y".to_owned(), NOW)
        .expect("text");
    let mut store = open(&disk);
    assert!(text(&mut store, 0, NOW).1.is_some());
    assert!(text(&mut store, 1, NOW).1.is_none());
    assert_eq!(disk.count(":text:"), ARTIFACT_CACHE_MAX_TEXTS);

    // Three texts of 400 KiB pass 1 MiB together. One that doubles when escaped is over the limit alone.
    for n in 0..3 {
        store
            .put_text(ENV, &id(n), "artv_9", "big", "z".repeat(400 * 1024), NOW)
            .expect("text");
    }
    assert_eq!(disk.count(":artv_9:big"), 2);
    let escaped = "\n".repeat(300 * 1024);
    assert!(
        store
            .put_text(ENV, &id(4), "artv_9", "esc", escaped, NOW)
            .expect("text")
    );
    assert_eq!(disk.count(":artv_9:esc"), 0);
}

#[test]
fn a_damaged_index_with_impossible_sizes_lets_those_texts_go() {
    let disk = Disk::default();
    let mut store = open(&disk);
    for n in 0..4 {
        store
            .apply_detail_snapshot(ENV, detail(n, 1), NOW)
            .expect("detail");
    }
    let row = |n: usize| format!("text:{}:artv_1:sha", id(n));
    for n in 0..3 {
        disk.seed(&row(n), &json!({ "value": "old", "savedAtMs": NOW }));
    }
    let keys: Vec<String> = (0..3)
        .map(|n| format!("artifacts:v1:{ENV}:{}", row(n)))
        .collect();
    disk.seed(
        "text-index",
        &json!({ "keys": keys, "sizes": [usize::MAX, usize::MAX, 10] }),
    );
    let mut store = open(&disk);
    store
        .put_text(ENV, &id(3), "artv_1", "sha", "new".to_owned(), NOW)
        .expect("text");
    let mut store = open(&disk);
    let kept: Vec<usize> = (0..4)
        .filter(|&n| text(&mut store, n, NOW).1.is_some())
        .collect();
    assert_eq!(kept, [2, 3]);
}

#[test]
fn a_partial_list_or_one_event_keeps_what_was_stored() {
    let disk = Disk::default();
    filled(&disk);
    let mut store = open(&disk);
    store
        .apply_changed_event(ENV, &event(4, 1, false), NOW)
        .expect("event");
    assert_eq!(listed(&mut open(&disk), NOW), ["A1", "A2", "A3", "A4"]);

    let mut store = open(&disk);
    store
        .apply_list_snapshot(ENV, vec![record(5, 1)], false, NOW)
        .expect("page");
    assert_eq!(listed(&mut open(&disk), NOW).len(), 5);

    // A failed read must not let one event replace the stored list.
    let mut store = open(&disk);
    disk.down.set(true);
    store
        .apply_changed_event(ENV, &event(6, 1, false), NOW)
        .expect("event");
    assert!(store.status(ENV).failures > 0 && !store.status(ENV).hydrated);
    disk.down.set(false);
    store
        .apply_changed_event(ENV, &event(7, 1, false), NOW)
        .expect("event");
    assert_eq!(listed(&mut open(&disk), NOW).len(), 7);

    // A complete list drops the rows of artifacts it leaves out, also those this process never read.
    let mut store = open(&disk);
    store
        .apply_list_snapshot(ENV, vec![record(2, 1)], true, NOW)
        .expect("list");
    assert_eq!((disk.count(":detail:"), disk.count(":text:")), (1, 1));
    let mut store = open(&disk);
    assert_eq!(listed(&mut store, NOW), ["A2"]);
    assert!(text(&mut store, 1, NOW).1.is_none());
}

#[test]
fn an_older_stored_detail_is_marked_stale_and_stays_out_of_memory() {
    let disk = Disk::default();
    filled(&disk);
    let mut store = open(&disk);
    store
        .apply_changed_event(ENV, &event(1, 2, false), NOW)
        .expect("event");
    for _ in 0..2 {
        let read = store.read_detail(ENV, &id(1), NOW);
        assert_eq!(
            (read.tier, read.stale),
            (ArtifactCacheTier::Persistent, true)
        );
    }
    assert!(store.memory().get_detail(ENV, &id(1)).is_none());
    store
        .apply_detail_snapshot(ENV, detail(1, 2), NOW)
        .expect("detail");
    assert!(!open(&disk).read_detail(ENV, &id(1), NOW).stale);
}

#[test]
fn a_deleted_artifact_does_not_come_back() {
    let disk = Disk::default();
    let mut store = filled(&disk);
    store
        .apply_changed_event(ENV, &event(1, 1, true), NOW)
        .expect("delete");
    store.remove_artifact(ENV, &id(2)).expect("remove");
    // Replies that were on their way.
    for n in [1, 2] {
        store
            .apply_detail_snapshot(ENV, detail(n, 1), NOW + 10)
            .expect("late detail");
        assert!(
            !store
                .put_text(ENV, &id(n), "artv_1", "sha", "late".to_owned(), NOW + 10)
                .expect("late")
        );
    }
    let late = vec![record(1, 1), record(2, 1), record(3, 1)];
    store
        .apply_list_snapshot(ENV, late.clone(), true, NOW + 20)
        .expect("late list");
    assert_eq!(listed(&mut store, NOW + 20), ["A3"]);
    assert_eq!((disk.count(":detail:"), disk.count(":text:")), (0, 0));
    // Much later the computer is right.
    store
        .apply_list_snapshot(ENV, late, true, NOW + 100_000)
        .expect("list");
    assert_eq!(listed(&mut store, NOW + 100_000).len(), 3);

    // The store refuses the delete: the caller is told, nothing is read back, and it goes on the next call.
    let disk = Disk::default();
    let mut store = filled(&disk);
    disk.down.set(true);
    assert!(store.remove_artifact(ENV, &id(1)).is_err());
    assert!(store.status(ENV).delete_pending);
    disk.down.set(false);
    assert!(text(&mut store, 1, NOW).1.is_none());
    assert_eq!(
        (disk.count(&id(1)), store.status(ENV).delete_pending),
        (0, false)
    );
}

#[test]
fn a_delete_learned_from_a_list_or_followed_by_an_empty_one_holds_too() {
    // Android applies the event and then also removes the artifact itself.
    for (by_event, by_call) in [(true, false), (true, true), (false, false)] {
        let disk = Disk::default();
        let mut store = open(&disk);
        store
            .apply_list_snapshot(ENV, vec![record(1, 1)], true, NOW)
            .expect("list");
        if by_event {
            store
                .apply_changed_event(ENV, &event(1, 1, true), NOW)
                .expect("delete");
        }
        if by_call {
            store.remove_artifact(ENV, &id(1)).expect("remove");
        }
        store
            .apply_list_snapshot(ENV, vec![], true, NOW)
            .expect("empty list");
        store
            .apply_detail_snapshot(ENV, detail(1, 1), NOW + 10)
            .expect("late detail");
        assert!(
            !store
                .put_text(ENV, &id(1), "artv_1", "sha", "late".to_owned(), NOW + 10)
                .expect("late text")
        );
        assert!(listed(&mut store, NOW + 10).is_empty(), "{by_event}");
        assert!(listed(&mut open(&disk), NOW + 10).is_empty(), "{by_event}");
    }
    // An old list reply hid a new artifact. The next list shows it at once, and its detail is kept again.
    let mut store = open(&Disk::default());
    store
        .apply_changed_event(ENV, &event(1, 1, false), NOW)
        .expect("created");
    for (records, count) in [(vec![], 0), (vec![record(1, 1)], 1)] {
        store
            .apply_list_snapshot(ENV, records, true, NOW + 1)
            .expect("list");
        assert_eq!(listed(&mut store, NOW + 1).len(), count);
    }
    store
        .apply_detail_snapshot(ENV, detail(1, 1), NOW + 2)
        .expect("detail");
    assert!(store.memory().get_detail(ENV, &id(1)).is_some());
    // iOS clears an environment by removing each artifact and then applying an empty list. Signing in again works.
    store.remove_artifact(ENV, &id(1)).expect("remove");
    for records in [vec![], vec![record(1, 1)]] {
        store
            .apply_list_snapshot(ENV, records, true, NOW + 3)
            .expect("list");
    }
    assert_eq!(listed(&mut store, NOW + 3), ["A1"]);
}

#[test]
fn clearing_retiring_and_reopening_an_environment() {
    let disk = Disk::default();
    let mut store = filled(&disk);
    // Another environment whose id starts with this one's.
    let near = format!("{ENV}:list");
    store
        .apply_list_snapshot(&near, vec![record(9, 1)], true, NOW)
        .expect("near");
    disk.down.set(true);
    assert!(store.clear_environment(ENV).is_err());
    assert!(store.read_list(ENV, NOW).value.is_none());
    disk.down.set(false);
    assert!(store.read_list(ENV, NOW).value.is_none());
    assert_eq!(disk.rows.borrow().len(), 1);
    assert_eq!(
        open(&disk)
            .read_list(&near, NOW)
            .value
            .map(|list| list.len()),
        Some(1)
    );

    // Rows left from long ago, too large to scan together, do not block a clear.
    for n in 0..12 {
        let old = json!("x".repeat(1 << 20));
        disk.seed(&format!("text:{}:artv_1:sha", id(n)), &old);
    }
    store.clear_environment(ENV).expect("clear");
    assert_eq!(disk.rows.borrow().len(), 1);

    // The same account signs in again.
    store
        .apply_list_snapshot(ENV, vec![record(1, 1)], true, NOW)
        .expect("list");
    assert_eq!(listed(&mut open(&disk), NOW), ["A1"]);

    disk.down.set(true);
    assert!(store.retire_environment(ENV).is_err());
    assert!(store.reopen_environment(ENV).is_err());
    disk.down.set(false);
    store
        .apply_list_snapshot(ENV, vec![record(1, 1)], true, NOW)
        .expect("late list");
    store
        .apply_detail_snapshot(ENV, detail(1, 1), NOW)
        .expect("late detail");
    store
        .apply_changed_event(ENV, &event(1, 1, false), NOW)
        .expect("late event");
    assert!(
        !store
            .put_text(ENV, &id(1), "artv_1", "sha", "late".to_owned(), NOW)
            .expect("late")
    );
    assert!(listed(&mut store, NOW).is_empty());
    store.reopen_environment(ENV).expect("reopen");
    assert_eq!(disk.rows.borrow().len(), 1);
    store
        .apply_list_snapshot(ENV, vec![record(2, 1)], true, NOW)
        .expect("list");
    assert_eq!(listed(&mut open(&disk), NOW), ["A2"]);
}

#[test]
fn a_store_attached_later_takes_over_what_memory_learned() {
    let disk = Disk::default();
    filled(&disk);
    let limits = ArtifactCacheLimits::default();
    let mut store: Store = PersistentArtifactStore::new(limits, None).expect("store");
    store
        .apply_changed_event(ENV, &event(1, 1, true), NOW)
        .expect("delete");
    store
        .apply_changed_event(ENV, &event(2, 5, false), NOW)
        .expect("newer");
    store.attach(disk.clone());
    // 1 stays deleted, 2 keeps the newer record, 3 comes from the store.
    assert_eq!(listed(&mut store, NOW), ["A2", "A3"]);
    assert_eq!(disk.count(&id(1)), 0);
    let kept = store
        .memory()
        .get_record(ENV, &id(2))
        .map(|record| record.latest_version);
    assert_eq!(kept, Some(5));

    let mut store: Store = PersistentArtifactStore::new(limits, None).expect("store");
    store.clear_environment(ENV).expect("clear");
    store
        .apply_list_snapshot(ENV, vec![record(8, 1)], false, NOW)
        .expect("list");
    store.attach(disk.clone());
    assert_eq!(listed(&mut store, NOW), ["A8"]);
    assert_eq!(listed(&mut open(&disk), NOW), ["A8"]);
}

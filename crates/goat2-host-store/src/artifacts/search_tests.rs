//! Content search, stored summaries and their backfill.

use std::sync::Mutex;

use goat2_contracts::{ArtifactSearchIn, ArtifactSort};

use super::sweep_tests::finish;
use super::tests::{config, create_req, open, replace};
use super::*;

fn query(text: &str) -> LibraryQuery {
    LibraryQuery {
        filter: LibraryFilter {
            query: Some(text.into()),
            search_in: ArtifactSearchIn::Content,
            ..Default::default()
        },
        sort: ArtifactSort::Updated,
        limit: None,
        cursor: None,
    }
}

fn hits(store: &ArtifactStore, text: &str) -> Vec<String> {
    let page = store.query(&query(text)).unwrap();
    let facets = store.facets(&query(text).filter).unwrap();
    assert_eq!(facets.total, page.items.len() as u64, "{text}");
    page.items.into_iter().map(|a| a.title).collect()
}

fn create(store: &ArtifactStore, title: &str, text: &str) -> ArtifactId {
    store
        .create(create_req(title, text))
        .unwrap()
        .artifact
        .artifact_id
}

fn delete(store: &ArtifactStore, id: &ArtifactId) {
    let req = DeleteArtifact {
        request: None,
        artifact_id: id.clone(),
        expected_version: None,
    };
    store.delete(&req).unwrap();
}

/// Whether the raw index still holds the word.
fn stored(store: &ArtifactStore, word: &str) -> bool {
    let conn = store.writer();
    let mut stmt = conn.prepare("SELECT block FROM artifact_fts_data").unwrap();
    let blocks: Vec<Vec<u8>> = stmt
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let word = word.as_bytes();
    blocks
        .iter()
        .any(|block| block.windows(word.len()).any(|w| w == word))
}

#[test]
fn two_korean_characters_find_a_word_with_an_ending() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    create(
        &store,
        "ko",
        "<p>오늘 배포했습니다. Release notes for Café</p>",
    );
    create(
        &store,
        "decomposed",
        "\u{1107}\u{1162}\u{1111}\u{1169} done",
    );
    for word in ["배포", "\u{1107}\u{1162}\u{1111}\u{1169}", "배"] {
        let mut found = hits(&store, word);
        found.sort();
        assert_eq!(found, ["decomposed", "ko"], "{word}");
    }
    assert_eq!(hits(&store, "RELEASE not"), ["ko"]);
    assert_eq!(hits(&store, "cafe"), ["ko"]);
    assert_eq!(hits(&store, "release missing"), Vec::<String>::new());
    // Titles are another search.
    assert_eq!(hits(&store, "decomposed"), Vec::<String>::new());
}

#[test]
fn only_the_latest_version_is_found_and_a_deleted_one_never() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let id = create(&store, "a", "firstword");
    store.update(replace(&id, 1, "secondword")).unwrap();
    assert_eq!(hits(&store, "firstword"), Vec::<String>::new());
    assert_eq!(hits(&store, "secondword"), ["a"]);
    store.set_archived(&id, true).unwrap();
    assert_eq!(hits(&store, "secondword"), Vec::<String>::new());
    store.set_archived(&id, false).unwrap();
    delete(&store, &id);
    assert_eq!(hits(&store, "secondword"), Vec::<String>::new());
    let left: i64 = store
        .writer()
        .query_row("SELECT (SELECT COUNT(*) FROM artifact_search_docs) + (SELECT COUNT(*) FROM artifact_previews)", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn deleted_and_replaced_words_leave_the_index_file() {
    // Many small segments, and one that a merge already made of them.
    for merged in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let id = create(&store, "gone", "zqxsecretone");
        let kept = create(&store, "kept", "zqxsecrettwo");
        for n in 0..40 {
            create(&store, "other", &format!("filler number {n}"));
        }
        if merged {
            store
                .writer()
                .execute(
                    "INSERT INTO artifact_fts (artifact_fts) VALUES ('optimize')",
                    [],
                )
                .unwrap();
        }
        delete(&store, &id);
        store.update(replace(&kept, 1, "harmless")).unwrap();
        finish(&store, RecoveryReport::default());
        assert!(!stored(&store, "secretone"), "merged {merged}");
        assert!(!stored(&store, "secrettwo"), "merged {merged}");
        assert_eq!(hits(&store, "harmless"), ["kept"]);
        assert_eq!(hits(&store, "filler").len(), 40);
    }
}

#[test]
fn any_text_is_a_safe_search() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    create(&store, "a", "alpha AND beta NEAR gamma");
    for text in [
        "\"alpha",
        "alpha*",
        "NOT alpha",
        "body:alpha",
        "(alpha",
        "alpha OR",
        "^alpha",
        "a-b\0c",
        "NEAR(alpha beta)",
    ] {
        store.query(&query(text)).unwrap();
    }
    assert_eq!(hits(&store, "alpha AND beta"), ["a"]);
    assert_eq!(hits(&store, "\"al\""), ["a"]);
    for nothing in ["***", "\"\"", "—"] {
        assert_eq!(hits(&store, nothing), Vec::<String>::new(), "{nothing}");
    }
}

#[test]
fn scripts_are_not_text_and_a_summary_fits_its_limit() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let page = format!(
        "<title>T</title><script>hiddenword()</script><!-- commentword --><p title='a>b'>{}</p>",
        "가나다 😀 ".repeat(500)
    );
    let id = create(&store, "a", &page);
    assert_eq!(hits(&store, "hiddenword"), Vec::<String>::new());
    assert_eq!(hits(&store, "commentword"), Vec::<String>::new());
    assert_eq!(hits(&store, "가나"), ["a"]);
    let latest = store.get(&id).unwrap().latest_version_id;
    let (stored, truncated): (String, bool) = store
        .writer()
        .query_row("SELECT body, truncated FROM artifact_previews", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert!(truncated && stored.len() <= 2_048 && stored.starts_with("T 가나다 😀"));
    assert_eq!(store.previews(&[latest]).unwrap().previews[0].text, stored);
}

type Migrated = (ArtifactStore, Vec<ArtifactId>);

/// A schema 4 store with these artifacts, opened again at schema 5 with nothing indexed yet.
fn migrated(
    dir: &Path,
    texts: &[(&str, &str)],
    fail: Option<FailHook>,
) -> (ArtifactStore, Vec<ArtifactId>) {
    let ids = {
        let store = open(dir);
        let ids = texts
            .iter()
            .map(|(title, text)| create(&store, title, text))
            .collect();
        schema_v5::undo(&store.writer());
        ids
    };
    let mut cfg = config(dir);
    cfg.fail = fail;
    (ArtifactStore::open(cfg).unwrap().0, ids)
}

#[test]
fn the_backfill_says_it_is_running_and_ends_past_a_damaged_text() {
    let dir = tempfile::tempdir().unwrap();
    let (store, ids) = migrated(dir.path(), &[("a", "alpha"), ("b", "beta")], None);
    let blob = blobs::final_path(store.root(), &sha256_hex(b"beta"));
    std::fs::write(blob, b"broken").unwrap();
    assert!(store.query(&query("alpha")).unwrap().indexing);
    assert!(store.facets(&query("alpha").filter).unwrap().indexing);
    let mut title = query("a");
    title.filter.search_in = ArtifactSearchIn::Title;
    assert!(
        !store.query(&title).unwrap().indexing,
        "a title search is complete"
    );
    finish(&store, RecoveryReport::default());
    let page = store.query(&query("alpha")).unwrap();
    assert!(!page.indexing);
    assert_eq!(page.items[0].artifact_id, ids[0]);
    // The sweep writes nothing when there is nothing to do.
    let revision = page.revision;
    finish(&store, RecoveryReport::default());
    assert_eq!(store.query(&query("alpha")).unwrap().revision, revision);
}

#[test]
fn an_update_during_the_backfill_keeps_the_newer_text() {
    let dir = tempfile::tempdir().unwrap();
    let slot: Arc<Mutex<Option<Migrated>>> = Arc::default();
    let inner = slot.clone();
    let hook: FailHook = Arc::new(move |at| {
        if at == FailPoint::SweepBeforeFiling
            && let Some((store, ids)) = inner.lock().unwrap().take()
        {
            store.update(replace(&ids[0], 1, "newer")).unwrap();
            delete(&store, &ids[1]);
        }
        FailAction::Continue
    });
    let (store, ids) = migrated(dir.path(), &[("a", "older"), ("b", "removed")], Some(hook));
    *slot.lock().unwrap() = Some((store.clone(), ids));
    finish(&store, RecoveryReport::default());
    assert!(
        slot.lock().unwrap().is_none(),
        "the changes ran inside the sweep"
    );
    assert_eq!(hits(&store, "newer"), ["a"]);
    assert_eq!(hits(&store, "older"), Vec::<String>::new());
    assert_eq!(hits(&store, "removed"), Vec::<String>::new());
    assert!(!store.query(&query("newer")).unwrap().indexing);
}

/// Runs the sweep up to its merge of the content index and a few steps into it.
fn sweep_into_the_merge(store: &ArtifactStore) -> Sweep {
    let mut sweep = Sweep::default();
    while !sweep.is_merging() {
        store.sweep_step(&mut sweep).unwrap();
    }
    for _ in 0..3 {
        store.sweep_step(&mut sweep).unwrap();
    }
    assert!(sweep.is_merging(), "the index is too small for this test");
    sweep
}

#[test]
fn a_word_deleted_during_the_merge_leaves_at_the_next_sweep() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let first = create(&store, "first", "removed before");
    // The merge copies words in order, so this one is copied by its first step.
    let second = create(&store, "second", "0000secret");
    for part in 0..8 {
        let mut conn = store.writer();
        let tx = conn.transaction().unwrap();
        for n in 0..12 {
            let text: String = (0..6_000).map(|w| format!("w{part}x{n}x{w} ")).collect();
            let digest = search::Digest::new(&ArtifactKind::Markdown, &text);
            search::store_digest(&tx, &format!("filler-{part}-{n}"), "v", &digest).unwrap();
        }
        tx.commit().unwrap();
    }
    delete(&store, &first);
    let mut sweep = sweep_into_the_merge(&store);
    delete(&store, &second);
    while !sweep.is_done() {
        store.sweep_step(&mut sweep).unwrap();
    }
    finish(&store, RecoveryReport::default());
    assert!(!stored(&store, "0000secret"));
}

/// How the artifact is filed: its purpose and the rule that chose it.
fn filed(store: &ArtifactStore, id: &ArtifactId) -> (String, Option<String>) {
    store
        .writer()
        .query_row(
            "SELECT purpose, purpose_rule FROM artifacts WHERE artifact_id = ?1",
            [id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

const APP: &str = "<button>countme</button><script>let n = 0;</script>";

#[test]
fn a_text_that_cannot_be_read_now_is_filed_and_indexed_later() {
    let dir = tempfile::tempdir().unwrap();
    let (store, ids) = migrated(dir.path(), &[("Thing", APP)], None);
    let id = &ids[0];
    let try_now = || {
        store.apply_rules(id);
        finish(&store, RecoveryReport::default());
    };
    let assert_waiting = || {
        assert_eq!(filed(&store, id), ("other".into(), None));
        assert!(store.query(&query("countme")).unwrap().indexing);
    };
    // Every read is taken.
    let permits: Vec<_> = (0..store.inner.limits.max_concurrent_reads)
        .map(|_| store.inner.reads.try_acquire().unwrap())
        .collect();
    try_now();
    drop(permits);
    assert_waiting();
    // The disk answers with an error: no system reads a folder as a file.
    let blob = blobs::final_path(store.root(), &sha256_hex(APP.as_bytes()));
    let aside = dir.path().join("aside");
    std::fs::rename(&blob, &aside).unwrap();
    std::fs::create_dir(&blob).unwrap();
    try_now();
    assert_waiting();
    std::fs::remove_dir(&blob).unwrap();
    std::fs::rename(&aside, &blob).unwrap();
    finish(&store, RecoveryReport::default());
    assert_eq!(filed(&store, id).0, "app");
    assert_eq!(hits(&store, "countme"), ["Thing"]);
}

#[test]
fn a_failed_step_does_not_keep_the_artifacts_after_it_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let texts: Vec<String> = (0..40).map(|n| format!("common text {n}")).collect();
    let texts: Vec<(&str, &str)> = texts.iter().map(|text| ("t", text.as_str())).collect();
    let failed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let once = failed.clone();
    let hook: FailHook = Arc::new(move |at| {
        if at == FailPoint::SweepBeforeFiling && !once.swap(true, Ordering::SeqCst) {
            return FailAction::FailIo;
        }
        FailAction::Continue
    });
    let (store, _) = migrated(dir.path(), &texts, Some(hook));
    let mut sweep = Sweep::default();
    let mut errors = 0;
    while !sweep.is_done() {
        errors += usize::from(store.sweep_step(&mut sweep).is_err());
    }
    assert_eq!(errors, 1);
    assert_eq!(hits(&store, "common").len(), 8, "the second batch of 32");
    finish(&store, RecoveryReport::default());
    assert_eq!(hits(&store, "common").len(), 40);
}

#[test]
fn the_backfill_stops_at_the_free_space_floor() {
    let dir = tempfile::tempdir().unwrap();
    drop(migrated(dir.path(), &[("a", "alpha")], None));
    let mut cfg = config(dir.path());
    cfg.limits.min_free_disk_bytes = u64::MAX;
    let store = ArtifactStore::open(cfg).unwrap().0;
    finish(&store, RecoveryReport::default());
    let page = store.query(&query("alpha")).unwrap();
    assert!(page.items.is_empty() && page.indexing);
    drop(store);
    let store = open(dir.path());
    finish(&store, RecoveryReport::default());
    assert_eq!(hits(&store, "alpha"), ["a"]);
}

#[test]
fn a_very_long_search_uses_its_longest_words() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let short: String = (b'a'..=b't').map(|c| format!("{} ", c as char)).collect();
    create(&store, "without", &short);
    create(&store, "with", &format!("{short} zebra"));
    assert_eq!(hits(&store, &format!("{short} zebra")), ["with"]);
}

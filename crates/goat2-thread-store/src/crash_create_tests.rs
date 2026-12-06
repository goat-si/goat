//! Crash tests that stop `create_thread` part way (`testing::create_thread_stopping_after`).
//!
//! They live in the crate (unit tests) because that helper writes half a header with no identity
//! check and is compiled only under `cfg(test)` or the `testing` feature; integration tests in
//! `tests/` would need a self dev-dependency with that feature, which the crate layer ratchet
//! (scripts/check-layers.py) refuses. Moved verbatim from the `tests/` files named per module.

#[path = "../tests/common/mod.rs"]
mod common;

/// From tests/write_gate.rs.
mod write_gate {
    use std::path::Path;

    use super::common::*;
    use goat2_thread_store::{Faults, Store, StoreOptions, testing};

    fn index_rows(dir: &Path) -> Vec<String> {
        let conn = rusqlite::Connection::open_with_flags(
            dir.join("cards.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let mut stmt = conn.prepare("SELECT id FROM cards ORDER BY id").unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Review R1 P1-4: whether an unfinished create committed is decided only from a handle whose
    /// identity was read; without one the folder and the creation intent stay. At 682014fef59 the
    /// create was abandoned (folder and row removed) from an unchecked read.
    #[test]
    fn an_unfinished_create_is_kept_when_its_logs_identity_cannot_be_read() {
        let dir = tempfile::tempdir().unwrap();
        {
            let (store, _) = open(dir.path());
            let _ = testing::create_thread_stopping_after(&store, tid("t"), created("t", "/w"), 3);
            testing::crash(store);
        }
        assert!(log_path(dir.path(), "t").exists());
        let (store, report) = Store::open(
            dir.path(),
            StoreOptions {
                faults: Faults {
                    fail_file_id: true,
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .expect("the store opens");
        assert!(
            report.abandoned_creates.is_empty(),
            "{:?}",
            report.abandoned_creates
        );
        drop(store);
        assert!(log_path(dir.path(), "t").exists(), "the folder was removed");
        assert_eq!(index_rows(dir.path()), vec!["t".to_string()]);
        let (_store, report) = open(dir.path());
        assert_eq!(report.abandoned_creates, vec!["t".to_string()]);
    }
}

/// From tests/review_fixes.rs.
mod review_fixes {
    use super::common::*;
    use goat2_thread_store::{Faults, Store, StoreError, StoreOptions, testing};

    fn open_with(
        dir: &std::path::Path,
        faults: Faults,
    ) -> goat2_thread_store::Result<(Store, goat2_thread_store::StartupReport)> {
        Store::open(
            dir,
            StoreOptions {
                faults,
                ..Default::default()
            },
        )
    }

    // Review round 8.
    fn trash_dirs(dir: &std::path::Path) -> Vec<String> {
        std::fs::read_dir(dir.join("threads"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with(".trash-"))
            .collect()
    }

    // (3) A transient I/O error at startup must not abandon a finished create.
    #[test]
    fn an_io_error_while_checking_a_creating_row_keeps_the_thread() {
        let dir = tempfile::tempdir().unwrap();
        {
            let (store, _) = open(dir.path());
            let _ = testing::create_thread_stopping_after(&store, tid("c"), created("c", "/w"), 4);
            testing::crash(store);
        }
        assert!(matches!(
            open_with(
                dir.path(),
                Faults {
                    fail_log_reads: true,
                    ..Default::default()
                }
            ),
            Err(StoreError::Io(_))
        ));
        assert!(
            dir.path().join("threads/c/goat.jsonl").exists(),
            "folder kept after an I/O error"
        );
        let (store, report) = open(dir.path());
        assert!(report.abandoned_creates.is_empty());
        assert!(
            store.card(&tid("c")).unwrap().is_some(),
            "the finished create is kept"
        );
    }

    #[test]
    fn a_complete_but_invalid_first_line_of_a_creating_row_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        {
            let (store, _) = open(dir.path());
            let _ = testing::create_thread_stopping_after(&store, tid("c"), created("c", "/w"), 4);
            testing::crash(store);
        }
        let text = log_text(dir.path(), "c");
        let header = text.lines().next().unwrap();
        std::fs::write(
            log_path(dir.path(), "c"),
            format!("{header}\n{{\"v\":1,\"seq\":1,\"type\":\"thread.created\"}}\n"),
        )
        .unwrap();
        let (_store, report) = open(dir.path());
        assert!(report.abandoned_creates.is_empty());
        assert_eq!(report.corrupt.len(), 1);
        assert!(dir.path().join("threads/c/goat.jsonl").exists());
    }

    // Review round 2: a committed create whose first line is longer than any fixed probe window.
    #[test]
    fn a_committed_create_with_a_huge_first_line_is_kept_after_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        {
            let (store, _) = open(dir.path());
            let _ = testing::create_thread_stopping_after(&store, tid("c"), created("c", "/w"), 4);
            testing::crash(store);
        }
        // Rewrite the first event with a 2 MiB title, as an older or other writer could have.
        let text = log_text(dir.path(), "c");
        let mut lines = text.lines();
        let header = lines.next().unwrap();
        let mut first: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        first["title"] = "t".repeat(2 * 1024 * 1024).into();
        std::fs::write(
            log_path(dir.path(), "c"),
            format!("{header}\n{}\n", serde_json::to_string(&first).unwrap()),
        )
        .unwrap();
        let (store, report) = open(dir.path());
        assert!(
            report.abandoned_creates.is_empty(),
            "{:?}",
            report.abandoned_creates
        );
        assert!(dir.path().join("threads/c/goat.jsonl").exists());
        assert!(store.card(&tid("c")).unwrap().is_some());
    }

    #[test]
    fn an_interrupted_recreation_after_a_failed_index_delete_shows_no_old_card() {
        let dir = tempfile::tempdir().unwrap();
        let t = tid("t");
        {
            let (store, _) = open(dir.path());
            store
                .create_thread(Some(t.clone()), created("old", "/w"))
                .unwrap();
            testing::set_faults(
                &store,
                Faults {
                    fail_delete_index: true,
                    ..Default::default()
                },
            );
            assert!(store.delete_thread(&t).is_err());
            testing::set_faults(&store, Faults::default());
            // Recreate the id and stop right after mkdir.
            assert!(
                testing::create_thread_stopping_after(&store, t.clone(), created("new", "/w"), 2)
                    .is_err()
            );
            testing::crash(store);
        }
        let (store, report) = open(dir.path());
        assert_eq!(report.abandoned_creates, vec!["t"]);
        assert!(
            store.find(&Default::default()).is_empty(),
            "the old card came back"
        );
        assert!(report.corrupt.is_empty(), "{:?}", report.corrupt);
    }

    // Review round 9.
    #[test]
    fn abandoning_a_create_syncs_the_threads_directory_before_dropping_the_row() {
        let dir = tempfile::tempdir().unwrap();
        {
            let (store, _) = open(dir.path());
            store
                .create_thread(Some(tid("t")), created("old", "/w"))
                .unwrap();
            testing::set_faults(
                &store,
                Faults {
                    fail_delete_dir_sync: true,
                    ..Default::default()
                },
            );
            assert!(store.delete_thread(&tid("t")).is_err());
            testing::set_faults(&store, Faults::default());
            // Same id recreated; the process dies after the creation intent (step 1).
            assert!(
                testing::create_thread_stopping_after(&store, tid("t"), created("new", "/w"), 1)
                    .is_err()
            );
            testing::crash(store);
        }
        // The directory still cannot be synced: the row must not be dropped.
        assert!(
            Store::open(
                dir.path(),
                StoreOptions {
                    faults: Faults {
                        fail_delete_dir_sync: true,
                        ..Default::default()
                    },
                    ..Default::default()
                }
            )
            .is_err()
        );
        assert_eq!(
            trash_dirs(dir.path()).len(),
            1,
            "old trash kept while the rename is not durable"
        );
        let (store, report) = open(dir.path());
        assert_eq!(report.abandoned_creates, vec!["t"]);
        assert!(store.find(&Default::default()).is_empty());
        assert!(trash_dirs(dir.path()).is_empty());
    }
}

/// From tests/restart.rs.
mod restart {
    use super::common::*;
    use goat2_thread_store::testing;

    #[test]
    fn incomplete_creates_are_abandoned_at_every_step() {
        for step in 1..=4u8 {
            let dir = tempfile::tempdir().unwrap();
            {
                let (store, _) = open(dir.path());
                let id = tid(&format!("c{step}"));
                assert!(
                    testing::create_thread_stopping_after(&store, id, created("x", "/w"), step)
                        .is_err()
                );
                testing::crash(store);
            }
            let (store, report) = open(dir.path());
            if step == 4 {
                // The log is complete: the create is finished at startup instead of abandoned.
                assert!(store.card(&tid("c4")).unwrap().is_some(), "step 4");
            } else {
                assert_eq!(
                    report.abandoned_creates,
                    vec![format!("c{step}")],
                    "step {step}"
                );
                assert!(
                    !dir.path().join(format!("threads/c{step}")).exists(),
                    "step {step}"
                );
                assert_eq!(report.threads, 0);
            }
        }
    }
}

/// From tests/compaction.rs.
mod compaction {
    use std::path::Path;

    use super::common::*;
    use goat2_thread_store::{Faults, Store, StoreError, StoreOptions, testing};

    const SMALL: u64 = 8 * 1024;

    fn open_with(dir: &Path, compact_bytes: u64, faults: Faults) -> Store {
        Store::open(
            dir,
            StoreOptions {
                compact_bytes,
                faults,
                ..Default::default()
            },
        )
        .unwrap()
        .0
    }

    #[test]
    fn a_folder_without_goat_jsonl_never_stops_the_store_from_opening() {
        // Review 23 HIGH: segment recovery ran before tail verification and turned a missing log into
        // an I/O error that failed Store::open.
        // (a) Rebuild with a create that stopped after its folder was made.
        let dir = tempfile::tempdir().unwrap();
        {
            let (store, _) = Store::open(dir.path(), StoreOptions::default()).unwrap();
            assert!(
                testing::create_thread_stopping_after(&store, tid("t"), created("c", "/w"), 2)
                    .is_err()
            );
            testing::crash(store);
        }
        std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
        let (_, report) = Store::open(dir.path(), StoreOptions::default()).unwrap();
        assert_eq!(report.unindexed.len(), 1, "{:?}", report.unindexed);
        assert!(
            report.unindexed[0].detail.contains("missing"),
            "{:?}",
            report.unindexed
        );
        // (b) A dirty row (active run) whose log is gone.
        let dir = tempfile::tempdir().unwrap();
        {
            let store = open_with(dir.path(), SMALL, Faults::default());
            let t = tid("t");
            store
                .create_thread(Some(t.clone()), created("run", "/w"))
                .unwrap();
            store
                .append(&t, vec![input("i1", "x"), started("r1", &["i1"])])
                .unwrap();
            testing::crash(store);
        }
        std::fs::remove_file(log_path(dir.path(), "t")).unwrap();
        let (store, report) = Store::open(dir.path(), StoreOptions::default()).unwrap();
        assert_eq!(report.corrupt.len(), 1, "{:?}", report.corrupt);
        // (c) First touch of a clean row whose log is gone reports corruption, not an I/O error.
        drop(store);
        let dir = tempfile::tempdir().unwrap();
        {
            let store = open_with(dir.path(), SMALL, Faults::default());
            store
                .create_thread(Some(tid("t")), created("clean", "/w"))
                .unwrap();
        }
        std::fs::remove_file(log_path(dir.path(), "t")).unwrap();
        let store = open_with(dir.path(), SMALL, Faults::default());
        let out = store.read(&tid("t"), None);
        assert!(matches!(out, Err(StoreError::CorruptLog { .. })), "{out:?}");
    }
}

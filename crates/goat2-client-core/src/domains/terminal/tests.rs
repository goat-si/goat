use crate::contracts::DEFAULT_DRAIN_BATCH_BYTES;

use super::{
    TerminalCursor, TerminalDimensions, TerminalDomainError, TerminalMetadataPatch,
    TerminalResizeOutcome, TerminalSessionInput, TerminalStatus, TerminalStore,
};

fn sample_input(id: &str) -> TerminalSessionInput {
    TerminalSessionInput {
        session_id: id.into(),
        environment_id: "env-mac".into(),
        thread_id: "thr-1".into(),
        cwd: "/Users/jun/repo".into(),
        title: "zsh".into(),
        dimensions: TerminalDimensions { cols: 80, rows: 24 },
        status: TerminalStatus::Running,
        reconnect_generation: 1,
        scrollback_limit: Some(500),
    }
}

#[test]
fn catalog_crud_and_active_session_selection() {
    let mut store = TerminalStore::default();
    let s1 = store.upsert_session(sample_input("t1")).expect("upsert t1");
    assert_eq!(s1.dimensions, TerminalDimensions { cols: 80, rows: 24 });
    store.upsert_session(sample_input("t2")).expect("upsert t2");

    assert_eq!(
        store.set_active_session(Some("t1")).expect("activate t1"),
        Some("t1".into())
    );
    assert_eq!(
        store.active_session().expect("active").session_id,
        "t1".to_owned()
    );

    assert!(matches!(
        store.set_active_session(Some("missing")),
        Err(TerminalDomainError::SessionNotFound { .. })
    ));

    // Removing the active session clears active selection cleanly.
    assert!(store.remove_session("t1"));
    assert!(store.active_session().is_none());
    assert_eq!(store.list_sessions().len(), 1);
}

#[test]
fn resize_validation_debounce_coalescing_cancellation_and_due_flush() {
    let mut store = TerminalStore::new(50);
    store.upsert_session(sample_input("t1")).expect("upsert");

    // Zero dimensions rejected.
    assert!(matches!(
        store.request_resize("t1", TerminalDimensions { cols: 0, rows: 24 }, 100),
        Err(TerminalDomainError::InvalidDimensions { cols: 0, rows: 24 })
    ));

    // Unchanged dimensions return Unchanged without scheduling.
    assert_eq!(
        store
            .request_resize("t1", TerminalDimensions { cols: 80, rows: 24 }, 100)
            .expect("unchanged"),
        TerminalResizeOutcome::Unchanged
    );
    assert_eq!(store.next_resize_deadline_ms(), None);

    // Coalesce rapid resizes into latest dimensions + updated deadline.
    assert_eq!(
        store
            .request_resize(
                "t1",
                TerminalDimensions {
                    cols: 100,
                    rows: 30
                },
                100
            )
            .expect("debounce 1"),
        TerminalResizeOutcome::Debounced { flush_at_ms: 150 }
    );
    assert_eq!(
        store
            .request_resize(
                "t1",
                TerminalDimensions {
                    cols: 120,
                    rows: 40
                },
                130
            )
            .expect("debounce 2"),
        TerminalResizeOutcome::Debounced { flush_at_ms: 180 }
    );
    assert_eq!(store.next_resize_deadline_ms(), Some(180));

    // Not yet due at t=179.
    assert!(store.flush_due_resizes(179).is_empty());
    assert_eq!(
        store.session("t1").expect("t1").dimensions,
        TerminalDimensions { cols: 80, rows: 24 }
    );

    // Flush due at t=180 commits 120x40.
    let commits = store.flush_due_resizes(180);
    assert_eq!(commits.len(), 1);
    assert_eq!(
        commits[0].dimensions,
        TerminalDimensions {
            cols: 120,
            rows: 40
        }
    );
    assert_eq!(
        store.session("t1").expect("t1").dimensions,
        TerminalDimensions {
            cols: 120,
            rows: 40
        }
    );

    // Scheduling then returning to committed size cancels debounce and emits ResizeCancelled.
    store
        .request_resize("t1", TerminalDimensions { cols: 90, rows: 25 }, 200)
        .expect("schedule");
    let _ = store.drain_changes(DEFAULT_DRAIN_BATCH_BYTES);
    let rev_before_cancel = store.revision();
    assert_eq!(
        store
            .request_resize(
                "t1",
                TerminalDimensions {
                    cols: 120,
                    rows: 40
                },
                210
            )
            .expect("cancel"),
        TerminalResizeOutcome::Cancelled
    );
    assert_eq!(store.next_resize_deadline_ms(), None);
    assert_eq!(store.revision(), rev_before_cancel + 1);
    let cancel_batch = store.drain_changes(DEFAULT_DRAIN_BATCH_BYTES);
    assert_eq!(cancel_batch.changes.len(), 1);
    assert!(matches!(
        cancel_batch.changes[0],
        super::TerminalChange::ResizeCancelled { .. }
    ));
}

#[test]
fn rejects_future_generation_duplicate_reconnect_and_clears_stale_lifecycle_state() {
    let mut store = TerminalStore::new(50);
    store.upsert_session(sample_input("t1")).expect("upsert");
    store.begin_reconnect("t1", 2).expect("gen 2");
    store
        .complete_reconnect(
            "t1",
            2,
            TerminalCursor {
                epoch: 5,
                byte_offset: 1024,
            },
        )
        .expect("complete reconnect");

    // Duplicate reconnect completion is rejected without resetting cursor.
    assert!(matches!(
        store.complete_reconnect(
            "t1",
            2,
            TerminalCursor {
                epoch: 0,
                byte_offset: 0,
            }
        ),
        Err(TerminalDomainError::Domain(_))
    ));
    assert_eq!(store.session("t1").expect("t1").cursor.byte_offset, 1024);

    // Future generation (3 while current is 2) rejected on metadata and exit.
    assert!(matches!(
        store.update_metadata("t1", 3, TerminalMetadataPatch::default()),
        Err(TerminalDomainError::StaleGeneration {
            current: 2,
            got: 3,
            ..
        })
    ));
    assert!(matches!(
        store.mark_exited("t1", 3, Some(1)),
        Err(TerminalDomainError::StaleGeneration {
            current: 2,
            got: 3,
            ..
        })
    ));

    // Pending resize cleared when upserted to new generation, and exit_code cleared on Running.
    store
        .request_resize(
            "t1",
            TerminalDimensions {
                cols: 100,
                rows: 30,
            },
            10,
        )
        .expect("schedule");
    store.mark_exited("t1", 2, Some(7)).expect("exit 7");
    let mut restarted = sample_input("t1");
    restarted.reconnect_generation = 3;
    restarted.status = TerminalStatus::Running;
    let s = store.upsert_session(restarted).expect("restart gen 3");
    assert_eq!(s.exit_code, None);
    assert_eq!(s.resize_state.pending, None);
}

#[test]
fn reconnect_generation_fencing_blocks_stale_metadata_and_completions() {
    let mut store = TerminalStore::default();
    store.upsert_session(sample_input("t1")).expect("upsert");

    // Begin reconnect to generation 2; generation 1 is now stale.
    assert_eq!(store.begin_reconnect("t1", 2).expect("gen 2"), 2);
    assert!(matches!(
        store.begin_reconnect("t1", 2),
        Err(TerminalDomainError::StaleGeneration {
            current: 2,
            got: 2,
            ..
        })
    ));

    // Stale metadata update from generation 1 rejected.
    assert!(matches!(
        store.update_metadata(
            "t1",
            1,
            TerminalMetadataPatch {
                title: Some("stale".into()),
                ..TerminalMetadataPatch::default()
            }
        ),
        Err(TerminalDomainError::StaleGeneration {
            current: 2,
            got: 1,
            ..
        })
    ));

    // Stale reconnect completion from generation 1 rejected.
    assert!(matches!(
        store.complete_reconnect(
            "t1",
            1,
            TerminalCursor {
                epoch: 5,
                byte_offset: 10,
            }
        ),
        Err(TerminalDomainError::StaleGeneration {
            current: 2,
            got: 1,
            ..
        })
    ));

    // Matching generation 2 succeeds and updates metadata & cursor.
    let reconnected = store
        .complete_reconnect(
            "t1",
            2,
            TerminalCursor {
                epoch: 5,
                byte_offset: 1024,
            },
        )
        .expect("complete gen 2");
    assert_eq!(reconnected.status, TerminalStatus::Running);
    assert_eq!(reconnected.cursor.epoch, 5);
    assert_eq!(reconnected.cursor.byte_offset, 1024);

    let meta = store
        .update_metadata(
            "t1",
            2,
            TerminalMetadataPatch {
                title: Some("cargo test".into()),
                scrollback_lines: Some(9999),
                alt_screen: Some(true),
                bell_delta: 2,
                last_output_at_ms: Some(500),
                ..TerminalMetadataPatch::default()
            },
        )
        .expect("update meta");
    assert_eq!(meta.title, "cargo test");
    // Clamped to scrollback_limit (500).
    assert_eq!(meta.scrollback_lines, 500);
    assert!(meta.alt_screen);
    assert_eq!(meta.bell_count, 2);
}

#[test]
fn closed_session_rejects_resize_and_pull_drain_batches() {
    let mut store = TerminalStore::default();
    store.upsert_session(sample_input("t1")).expect("upsert");
    assert!(store.close_session("t1").expect("close"));
    assert!(!store.close_session("t1").expect("idempotent close"));

    assert!(matches!(
        store.request_resize(
            "t1",
            TerminalDimensions {
                cols: 100,
                rows: 30
            },
            10
        ),
        Err(TerminalDomainError::SessionClosed { .. })
    ));

    let batch = store.drain_changes(DEFAULT_DRAIN_BATCH_BYTES);
    assert_eq!(batch.from_revision, 0);
    assert_eq!(batch.revision, store.revision());
    assert_eq!(batch.changes.len(), 2);
    assert!(!batch.has_more);
}

//! The conversation cache facade (Part 12 P12-15): the generation it owns, lazy opening that never happens in the
//! background, admission across a resign, stale work after a return, close, and config bounds. The lock proof over
//! 50 suspension cycles is in conversation_cache_cycles.rs.

use goat2_client_ffi::{
    CacheLifecycleOutcome, CachePhase, CacheQuiesceOutcome, CacheReadClass, CacheWriteClass,
    CacheWriteOp, CachedDelta, ConversationCache, ConversationCacheConfig, ConversationCacheError,
    default_conversation_cache_config,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn cache_in(dir: &Path) -> (Arc<ConversationCache>, PathBuf) {
    let db = dir.join("conversations.sqlite");
    let cache = ConversationCache::new(
        db.to_string_lossy().into_owned(),
        default_conversation_cache_config(),
    )
    .expect("new");
    (cache, db)
}

fn baseline(scope: &str, seq: u64, payload: &str) -> CacheWriteOp {
    CacheWriteOp::ReplaceBaseline {
        scope: scope.to_owned(),
        seq,
        payload: payload.as_bytes().to_vec(),
    }
}

fn stored(cache: &ConversationCache, scope: &str) -> Option<(u64, String)> {
    cache
        .load_scope(
            cache.generation(),
            CacheReadClass::Required,
            scope.to_owned(),
        )
        .expect("load")
        .map(|snap| {
            (
                snap.cursor_seq,
                String::from_utf8(snap.baseline).expect("utf8"),
            )
        })
}

#[test]
fn nothing_opens_before_the_first_operation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (cache, db) = cache_in(dir.path());
    assert_eq!(cache.generation(), 1);
    assert_eq!(cache.phase(), CachePhase::Active);
    assert_eq!(cache.open_connection_count(), 0);
    assert!(!cache.stats().opened);
    assert!(!db.exists(), "new() must not create the file");

    cache
        .write(1, CacheWriteClass::Optional, baseline("t1", 4, "hello"))
        .expect("write");
    assert!(db.exists());
    assert!(cache.stats().opened);
    assert!(cache.open_connection_count() >= 1);
    assert_eq!(stored(&cache, "t1"), Some((4, "hello".to_owned())));
}

#[test]
fn a_cache_never_opens_in_the_background() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (cache, db) = cache_in(dir.path());
    cache.will_resign_active();
    let report = cache.did_enter_background();
    assert_eq!(report.outcome, CacheQuiesceOutcome::NothingOpen);
    assert_eq!(report.open_connections_after, 0);
    assert_eq!(cache.phase(), CachePhase::Quiescent);

    for class in [CacheWriteClass::Essential, CacheWriteClass::Optional] {
        let err = cache
            .write(1, class, baseline("t1", 1, "x"))
            .expect_err("no write in the background");
        assert_eq!(err, ConversationCacheError::Suspended);
    }
    let err = cache
        .load_scope(1, CacheReadClass::Required, "t1".to_owned())
        .expect_err("no read in the background");
    assert_eq!(err, ConversationCacheError::Suspended);
    assert!(!db.exists(), "a background call must not create the file");
    assert_eq!(cache.open_connection_count(), 0);

    let back = cache.will_enter_foreground();
    assert_eq!(back.generation, 2);
    assert_eq!(back.outcome, CacheLifecycleOutcome::Applied);
    cache
        .write(2, CacheWriteClass::Optional, baseline("t1", 1, "x"))
        .expect("write after the return");
    assert!(db.exists());
}

#[test]
fn the_generation_moves_once_per_return_to_the_foreground() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (cache, _) = cache_in(dir.path());
    cache
        .write(1, CacheWriteClass::Optional, baseline("t", 1, "a"))
        .expect("open");

    // iOS: resign, background, willEnterForeground, didBecomeActive. Android sends the same four (host pause,
    // process stop, process start, host resume).
    assert_eq!(cache.will_resign_active().generation, 1);
    assert_eq!(cache.did_enter_background().generation, 1);
    let foreground = cache.will_enter_foreground();
    assert_eq!(
        (foreground.generation, foreground.outcome),
        (2, CacheLifecycleOutcome::Applied)
    );
    let active = cache.did_become_active();
    assert_eq!(
        (active.generation, active.outcome),
        (2, CacheLifecycleOutcome::NoChange)
    );

    // A resign that never reached the background (Control Center, a system alert): didBecomeActive bumps.
    cache.will_resign_active();
    let active = cache.did_become_active();
    assert_eq!(
        (active.generation, active.outcome),
        (3, CacheLifecycleOutcome::Applied)
    );

    // Calls with nothing to return from change nothing.
    assert_eq!(
        cache.will_enter_foreground().outcome,
        CacheLifecycleOutcome::NoChange
    );
    assert_eq!(
        cache.did_become_active().outcome,
        CacheLifecycleOutcome::NoChange
    );
    assert_eq!(cache.generation(), 3);
    assert_eq!(cache.phase(), CachePhase::Active);
}

#[test]
fn optional_work_waits_out_a_resign_and_essential_work_does_not() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (cache, _) = cache_in(dir.path());
    cache
        .write(1, CacheWriteClass::Optional, baseline("t", 1, "a"))
        .expect("open");
    cache.will_resign_active();
    assert_eq!(cache.phase(), CachePhase::Quiescing);
    assert_eq!(
        cache.write(1, CacheWriteClass::Optional, baseline("t", 2, "b")),
        Err(ConversationCacheError::Paused)
    );
    assert_eq!(
        cache.load_scope(1, CacheReadClass::Speculative, "t".to_owned()),
        Err(ConversationCacheError::Paused)
    );
    cache
        .write(1, CacheWriteClass::Essential, baseline("t", 3, "c"))
        .expect("essential write while resigning");
    assert_eq!(stored(&cache, "t"), Some((3, "c".to_owned())));
    cache.did_become_active();
    cache
        .write(2, CacheWriteClass::Optional, baseline("t", 4, "d"))
        .expect("optional write once active");
}

#[test]
fn a_cache_first_used_during_a_resign_starts_paused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (cache, db) = cache_in(dir.path());
    cache.will_resign_active();
    assert_eq!(
        cache.write(1, CacheWriteClass::Optional, baseline("t", 1, "a")),
        Err(ConversationCacheError::Paused)
    );
    assert!(!db.exists(), "refused optional work must not open the file");
    cache
        .write(1, CacheWriteClass::Essential, baseline("t", 1, "a"))
        .expect("essential write opens the cache");
    assert_eq!(cache.phase(), CachePhase::Quiescing);
    assert_eq!(
        cache.write(1, CacheWriteClass::Optional, baseline("t", 2, "b")),
        Err(ConversationCacheError::Paused)
    );
    let report = cache.did_enter_background();
    assert_eq!(report.outcome, CacheQuiesceOutcome::Closed);
    assert_eq!(report.open_connections_after, 0);
}

#[test]
fn work_from_before_a_return_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (cache, _) = cache_in(dir.path());
    cache
        .write(1, CacheWriteClass::Optional, baseline("t", 1, "first"))
        .expect("write");
    cache.will_resign_active();
    cache.did_enter_background();
    cache.will_enter_foreground();
    assert_eq!(
        cache.write(1, CacheWriteClass::Essential, baseline("t", 2, "stale")),
        Err(ConversationCacheError::StaleGeneration {
            submitted: 1,
            current: 2
        })
    );
    assert_eq!(
        cache.load_scope(1, CacheReadClass::Required, "t".to_owned()),
        Err(ConversationCacheError::StaleGeneration {
            submitted: 1,
            current: 2
        })
    );
    // The resumed cache reopens on the first operation of the new generation.
    assert_eq!(cache.open_connection_count(), 0);
    assert_eq!(stored(&cache, "t"), Some((1, "first".to_owned())));
    assert!(cache.open_connection_count() >= 1);
}

#[test]
fn deltas_append_after_a_baseline_and_survive_a_suspension() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (cache, _) = cache_in(dir.path());
    cache
        .write_batch(
            1,
            CacheWriteClass::Optional,
            vec![
                baseline("t", 10, "base"),
                CacheWriteOp::AppendDeltas {
                    scope: "t".to_owned(),
                    expected_cursor: 10,
                    deltas: vec![
                        CachedDelta {
                            seq: 11,
                            payload: b"d11".to_vec(),
                        },
                        CachedDelta {
                            seq: 12,
                            payload: b"d12".to_vec(),
                        },
                    ],
                },
            ],
        )
        .expect("batch");
    assert_eq!(
        cache.write(
            1,
            CacheWriteClass::Optional,
            CacheWriteOp::AppendDeltas {
                scope: "t".to_owned(),
                expected_cursor: 11,
                deltas: vec![CachedDelta {
                    seq: 12,
                    payload: b"dup".to_vec(),
                }],
            },
        ),
        Err(ConversationCacheError::CursorMismatch {
            scope: "t".to_owned(),
            expected: 11,
            actual: 12
        })
    );
    cache.will_resign_active();
    cache.did_enter_background();
    cache.will_enter_foreground();
    let snap = cache
        .load_scope(2, CacheReadClass::Required, "t".to_owned())
        .expect("load")
        .expect("scope");
    assert_eq!((snap.baseline_seq, snap.cursor_seq), (10, 12));
    assert_eq!(
        snap.deltas
            .iter()
            .map(|d| (d.seq, d.payload.clone()))
            .collect::<Vec<_>>(),
        vec![(11, b"d11".to_vec()), (12, b"d12".to_vec())]
    );
    assert_eq!(cache.verify_consistency(2).expect("verify"), vec![]);
    assert_eq!(
        cache
            .list_scopes(2, CacheReadClass::Required)
            .expect("list"),
        vec!["t".to_owned()]
    );
    cache
        .write(
            2,
            CacheWriteClass::Optional,
            CacheWriteOp::RemoveScope {
                scope: "t".to_owned(),
            },
        )
        .expect("remove");
    assert_eq!(stored(&cache, "t"), None);
}

#[test]
fn an_expiration_after_the_return_closes_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (cache, _) = cache_in(dir.path());
    cache
        .write(1, CacheWriteClass::Optional, baseline("t", 1, "a"))
        .expect("open");
    cache.will_resign_active();
    cache.did_enter_background();
    cache.will_enter_foreground();
    cache.did_become_active();
    cache
        .write(2, CacheWriteClass::Optional, baseline("t", 2, "b"))
        .expect("reopen");
    // A late expiration handler (the task already ended in the background) must not close the active cache.
    let late = cache.background_time_expiring();
    assert_eq!(late.outcome, CacheQuiesceOutcome::Stale);
    assert!(cache.open_connection_count() >= 1);
    assert_eq!(cache.phase(), CachePhase::Active);
    cache
        .write(2, CacheWriteClass::Optional, baseline("t", 3, "c"))
        .expect("still active");
}

#[test]
fn an_expiration_in_the_background_closes_at_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (cache, _) = cache_in(dir.path());
    cache
        .write(1, CacheWriteClass::Optional, baseline("t", 1, "a"))
        .expect("open");
    cache.will_resign_active();
    let first = cache.did_enter_background();
    assert_eq!(first.outcome, CacheQuiesceOutcome::Closed);
    let again = cache.background_time_expiring();
    assert_eq!(again.outcome, CacheQuiesceOutcome::AlreadyQuiescent);
    assert_eq!(again.open_connections_after, 0);
}

#[test]
fn shutdown_quiesces_and_refuses_later_work() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (cache, _) = cache_in(dir.path());
    cache
        .write(1, CacheWriteClass::Optional, baseline("t", 1, "a"))
        .expect("open");
    let report = cache.shutdown();
    assert_eq!(report.outcome, CacheQuiesceOutcome::Closed);
    assert_eq!(report.open_connections_after, 0);
    assert_eq!(cache.phase(), CachePhase::Closed);
    assert_eq!(
        cache.write(1, CacheWriteClass::Essential, baseline("t", 2, "b")),
        Err(ConversationCacheError::Closed)
    );
    assert_eq!(cache.shutdown().outcome, CacheQuiesceOutcome::NothingOpen);
    assert_eq!(
        cache.will_enter_foreground().outcome,
        CacheLifecycleOutcome::NoChange
    );
}

#[test]
fn a_config_out_of_range_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("c.sqlite").to_string_lossy().into_owned();
    let bad: [(&str, ConversationCacheConfig); 4] = [
        (
            "max_readers",
            ConversationCacheConfig {
                max_readers: 0,
                ..default_conversation_cache_config()
            },
        ),
        (
            "busy_timeout_ms",
            ConversationCacheConfig {
                busy_timeout_ms: 0,
                ..default_conversation_cache_config()
            },
        ),
        (
            "drain_budget_ms",
            ConversationCacheConfig {
                drain_budget_ms: 60_000,
                ..default_conversation_cache_config()
            },
        ),
        (
            "journal_size_limit_bytes",
            ConversationCacheConfig {
                journal_size_limit_bytes: u64::MAX,
                ..default_conversation_cache_config()
            },
        ),
    ];
    for (field, config) in bad {
        match ConversationCache::new(path.clone(), config) {
            Err(ConversationCacheError::InvalidConfig { reason }) => {
                assert!(reason.contains(field), "{field}: {reason}")
            }
            other => panic!(
                "{field}: expected InvalidConfig, got {:?}",
                other.map(|_| ())
            ),
        }
    }
    assert_eq!(default_conversation_cache_config().drain_budget_ms, 20);
}

#[test]
fn sealed_roster_survives_reopen_and_removal_preserves_the_thread() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (cache, _) = cache_in(dir.path());
    let roster = format!(r#"["bot-roster",1,"a","{}"]"#, "a".repeat(64));
    let thread = r#"["a","bot-roster"]"#;
    let at = 1_797_000_000_000;
    for op in [
        baseline(&roster, at, "sealed"),
        baseline(thread, 2, "thread"),
    ] {
        cache.write(1, CacheWriteClass::Optional, op).expect("save");
    }
    cache.did_enter_background();
    assert_eq!(cache.open_connection_count(), 0);
    cache.will_enter_foreground();
    cache.did_become_active();
    assert_eq!(stored(&cache, &roster), Some((at, "sealed".into())));
    cache
        .write(
            cache.generation(),
            CacheWriteClass::Essential,
            CacheWriteOp::RemoveScope {
                scope: roster.clone(),
            },
        )
        .expect("remove");
    cache.shutdown();
    let (reopened, _) = cache_in(dir.path());
    assert_eq!(stored(&reopened, &roster), None);
    assert_eq!(stored(&reopened, thread), Some((2, "thread".into())));
}

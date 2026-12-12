//! Lifecycle transitions and admission per phase (no child processes).

mod support;

use goat2_client_cache::{
    CacheConfig, CacheError, ClientCache, LifecycleOutcome, Phase, QuiesceOutcome, ReadClass,
    WriteClass,
};
use support::{append, baseline, open_cache};

#[test]
fn admission_follows_the_phase() {
    let (_dir, _db, cache) = open_cache(1);
    cache
        .write(1, WriteClass::Optional, baseline("s", 0, "b"))
        .expect("active optional write");
    cache
        .load_scope(1, ReadClass::Speculative, "s")
        .expect("active speculative read");

    assert_eq!(cache.pause_writes(1), LifecycleOutcome::Applied);
    assert_eq!(cache.phase(), Phase::Quiescing);
    assert!(matches!(
        cache.write(1, WriteClass::Optional, append("s", 0, &["x"])),
        Err(CacheError::Paused)
    ));
    assert!(matches!(
        cache.load_scope(1, ReadClass::Speculative, "s"),
        Err(CacheError::Paused)
    ));
    cache
        .write(1, WriteClass::Essential, append("s", 0, &["e"]))
        .expect("essential write while quiescing");
    cache
        .load_scope(1, ReadClass::Required, "s")
        .expect("required read while quiescing");
    assert!(cache.open_connection_count() > 0);

    let report = cache.quiesce_and_close(1, 1_000);
    assert_eq!(report.outcome, QuiesceOutcome::Closed);
    assert_eq!(report.phase, Phase::Quiescent);
    assert_eq!(
        (
            report.open_connections_after,
            report.active_transactions_after
        ),
        (0, 0)
    );
    assert!(matches!(
        cache.write(1, WriteClass::Essential, append("s", 1, &["late"])),
        Err(CacheError::Suspended)
    ));
    assert!(matches!(
        cache.load_scope(1, ReadClass::Required, "s"),
        Err(CacheError::Suspended)
    ));
    assert!(matches!(
        cache.verify_consistency(1),
        Err(CacheError::Suspended)
    ));
    assert_eq!(
        cache.open_connection_count(),
        0,
        "a refused call never reopens the file"
    );

    assert_eq!(cache.resume_writes(2), LifecycleOutcome::Applied);
    assert_eq!(cache.phase(), Phase::Resuming);
    assert_eq!(cache.open_connection_count(), 0, "reopen is lazy");
    let snap = cache
        .load_scope(2, ReadClass::Required, "s")
        .expect("first read reopens")
        .value
        .expect("scope");
    assert_eq!(cache.phase(), Phase::Active);
    assert!(cache.open_connection_count() > 0);
    assert_eq!(
        (snap.cursor_seq, snap.deltas.len()),
        (1, 1),
        "the essential write from the quiescing phase survived"
    );
}

#[test]
fn stale_lifecycle_events_are_ignored() {
    let (_dir, _db, cache) = open_cache(5);
    assert_eq!(cache.pause_writes(4), LifecycleOutcome::Stale);
    assert_eq!(
        cache.resume_writes(5),
        LifecycleOutcome::Stale,
        "resume needs a newer generation"
    );
    let report = cache.quiesce_and_close(4, 0);
    assert_eq!(report.outcome, QuiesceOutcome::Stale);
    assert_eq!(cache.phase(), Phase::Active);
    assert!(
        cache.open_connection_count() > 0,
        "a stale quiesce closes nothing"
    );

    assert_eq!(cache.pause_writes(5), LifecycleOutcome::Applied);
    assert_eq!(cache.pause_writes(5), LifecycleOutcome::NoChange);
    assert_eq!(
        cache.quiesce_and_close(5, 0).outcome,
        QuiesceOutcome::Closed
    );
    assert_eq!(
        cache.quiesce_and_close(5, 0).outcome,
        QuiesceOutcome::AlreadyQuiescent
    );
    assert_eq!(cache.pause_writes(5), LifecycleOutcome::NoChange);
    assert_eq!(cache.resume_writes(6), LifecycleOutcome::Applied);
    // A late quiesce from the previous background (generation 5) after the resume to 6 does nothing.
    assert_eq!(cache.quiesce_and_close(5, 0).outcome, QuiesceOutcome::Stale);
    assert_eq!(cache.phase(), Phase::Resuming);
}

#[test]
fn resign_without_background_resumes_in_place_and_fences_old_work() {
    let (_dir, _db, cache) = open_cache(1);
    cache
        .write(1, WriteClass::Essential, baseline("s", 0, "b"))
        .expect("baseline");
    assert_eq!(cache.pause_writes(1), LifecycleOutcome::Applied);
    let open = cache.open_connection_count();
    assert_eq!(cache.resume_writes(2), LifecycleOutcome::Applied);
    assert_eq!(cache.phase(), Phase::Active);
    assert_eq!(
        cache.open_connection_count(),
        open,
        "no close happened, nothing to reopen"
    );
    let late = cache.write(1, WriteClass::Essential, append("s", 0, &["late"]));
    assert!(
        matches!(
            late,
            Err(CacheError::StaleGeneration {
                submitted: 1,
                current: 2
            })
        ),
        "{late:?}"
    );
    let late_read = cache.load_scope(1, ReadClass::Required, "s");
    assert!(
        matches!(late_read, Err(CacheError::StaleGeneration { .. })),
        "{late_read:?}"
    );
    let snap = cache
        .load_scope(2, ReadClass::Required, "s")
        .expect("read")
        .value
        .expect("scope");
    assert_eq!(snap.cursor_seq, 0);
}

#[test]
fn a_newer_lifecycle_generation_is_adopted_and_fences_older_work() {
    let (_dir, _db, cache) = open_cache(1);
    assert_eq!(cache.pause_writes(3), LifecycleOutcome::Applied);
    assert_eq!(cache.generation(), 3);
    assert!(matches!(
        cache.write(1, WriteClass::Essential, baseline("s", 0, "b")),
        Err(CacheError::StaleGeneration { .. })
    ));
    cache
        .write(3, WriteClass::Essential, baseline("s", 0, "b"))
        .expect("current generation");
}

#[test]
fn quiesce_with_time_left_checkpoints_passively_before_closing() {
    let (dir, db, cache) = open_cache(1);
    cache
        .write(1, WriteClass::Essential, baseline("s", 0, "b"))
        .expect("baseline");
    for i in 0..20u64 {
        cache
            .write(1, WriteClass::Essential, append("s", i, &["payload"]))
            .expect("append");
    }
    let report = cache.quiesce_and_close(1, 5_000);
    let checkpoint = report.checkpoint.expect("checkpoint ran");
    assert!(checkpoint.complete);
    assert_eq!(checkpoint.log_frames, checkpoint.checkpointed_frames);
    assert!(!report.deadline_expired);
    assert_eq!(report.open_connections_after, 0);
    drop(cache);
    // The data is in the main file and readable by a fresh cache (and a fresh process).
    let reopened = ClientCache::open(&db, 7, CacheConfig::default()).expect("reopen");
    let snap = reopened
        .load_scope(7, ReadClass::Required, "s")
        .expect("read")
        .value
        .expect("scope");
    assert_eq!((snap.cursor_seq, snap.deltas.len()), (20, 20));
    assert!(reopened.verify_consistency(7).expect("verify").is_empty());
    drop(reopened);
    drop(dir);
}

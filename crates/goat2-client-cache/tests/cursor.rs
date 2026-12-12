//! Atomic baseline + cursor semantics of the four write kinds.

mod support;

use goat2_client_cache::{
    CacheError, CacheWrite, Delta, MAX_DELTAS_PER_APPEND, ReadClass, WriteClass,
};
use support::{append, baseline, open_cache};

#[test]
fn baseline_replacement_resets_deltas_and_cursor() {
    let (_dir, _db, cache) = open_cache(1);
    cache
        .write(1, WriteClass::Essential, baseline("s", 10, "b10"))
        .expect("baseline");
    cache
        .write(1, WriteClass::Essential, append("s", 10, &["a", "b", "c"]))
        .expect("append");
    let snap = cache
        .load_scope(1, ReadClass::Required, "s")
        .expect("read")
        .value
        .expect("scope");
    assert_eq!((snap.baseline_seq, snap.cursor_seq), (10, 13));
    assert_eq!(
        snap.deltas.iter().map(|d| d.seq).collect::<Vec<_>>(),
        vec![11, 12, 13]
    );
    cache
        .write(1, WriteClass::Essential, baseline("s", 40, "b40"))
        .expect("replace");
    let snap = cache
        .load_scope(1, ReadClass::Required, "s")
        .expect("read")
        .value
        .expect("scope");
    assert_eq!(
        (snap.baseline_seq, snap.cursor_seq, snap.deltas.len()),
        (40, 40, 0)
    );
    assert_eq!(snap.baseline, b"b40");
    let stale_append = cache.write(1, WriteClass::Essential, append("s", 13, &["d"]));
    assert!(
        matches!(
            stale_append,
            Err(CacheError::CursorMismatch {
                expected: 13,
                actual: 40,
                ..
            })
        ),
        "{stale_append:?}"
    );
}

#[test]
fn a_failing_op_rolls_back_the_whole_batch() {
    let (_dir, _db, cache) = open_cache(1);
    cache
        .write(1, WriteClass::Essential, baseline("a", 0, "a0"))
        .expect("a");
    cache
        .write(1, WriteClass::Essential, baseline("b", 0, "b0"))
        .expect("b");
    let batch = CacheWrite::Batch(vec![
        append("a", 0, &["a1"]),
        baseline("b", 9, "b9"),
        append("a", 5, &["bad"]),
    ]);
    assert!(matches!(
        cache.write(1, WriteClass::Essential, batch),
        Err(CacheError::CursorMismatch { .. })
    ));
    let a = cache
        .load_scope(1, ReadClass::Required, "a")
        .expect("read")
        .value
        .expect("a");
    let b = cache
        .load_scope(1, ReadClass::Required, "b")
        .expect("read")
        .value
        .expect("b");
    assert_eq!((a.cursor_seq, a.deltas.len()), (0, 0));
    assert_eq!(
        (b.baseline_seq, b.baseline.as_slice()),
        (0, b"b0".as_slice())
    );
}

#[test]
fn oversized_or_invalid_writes_are_refused_before_the_writer() {
    let (_dir, _db, cache) = open_cache(1);
    cache
        .write(1, WriteClass::Essential, baseline("s", 0, "b"))
        .expect("baseline");
    let deltas = (1..=MAX_DELTAS_PER_APPEND as u64 + 1)
        .map(|seq| Delta {
            seq,
            payload: vec![],
        })
        .collect();
    let too_many = cache.write(
        1,
        WriteClass::Essential,
        CacheWrite::AppendDeltas {
            scope: "s".into(),
            expected_cursor: 0,
            deltas,
        },
    );
    assert!(
        matches!(too_many, Err(CacheError::InvalidInput(_))),
        "{too_many:?}"
    );
    let huge = cache.write(
        1,
        WriteClass::Essential,
        CacheWrite::ReplaceBaseline {
            scope: "s".into(),
            seq: 1,
            payload: vec![0; 9 * 1024 * 1024],
        },
    );
    assert!(matches!(huge, Err(CacheError::InvalidInput(_))), "{huge:?}");
    let nested = cache.write(
        1,
        WriteClass::Essential,
        CacheWrite::Batch(vec![CacheWrite::Batch(vec![])]),
    );
    assert!(
        matches!(nested, Err(CacheError::InvalidInput(_))),
        "{nested:?}"
    );
    let seq = cache.write(1, WriteClass::Essential, baseline("s", u64::MAX, "b"));
    assert!(matches!(seq, Err(CacheError::InvalidInput(_))), "{seq:?}");
    assert_eq!(cache.stats().committed_writes, 1);
}

#[test]
fn remove_and_list_scopes() {
    let (_dir, _db, cache) = open_cache(1);
    for s in ["c", "a", "b"] {
        cache
            .write(1, WriteClass::Essential, baseline(s, 0, s))
            .expect("baseline");
    }
    cache
        .write(1, WriteClass::Essential, append("b", 0, &["x"]))
        .expect("append");
    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::RemoveScope { scope: "b".into() },
        )
        .expect("remove");
    assert_eq!(
        cache
            .list_scopes(1, ReadClass::Required)
            .expect("list")
            .value,
        vec!["a".to_string(), "c".to_string()]
    );
    assert_eq!(
        cache
            .load_scope(1, ReadClass::Required, "b")
            .expect("read")
            .value,
        None
    );
    assert!(cache.verify_consistency(1).expect("verify").is_empty());
}

#[test]
fn verify_reports_a_cursor_ahead_of_its_deltas() {
    let (_dir, db, cache) = open_cache(1);
    cache
        .write(1, WriteClass::Essential, baseline("s", 0, "b"))
        .expect("baseline");
    cache
        .write(1, WriteClass::Essential, append("s", 0, &["1", "2"]))
        .expect("append");
    assert!(cache.verify_consistency(1).expect("verify").is_empty());
    // Corrupt the file from outside the cache: cursor ahead of baseline + deltas, and an orphan delta.
    let raw = rusqlite::Connection::open(&db).expect("raw");
    raw.execute_batch("UPDATE scopes SET cursor_seq = 5 WHERE scope = 's'; INSERT INTO deltas VALUES ('ghost', 1, x'00', 1);").expect("corrupt");
    drop(raw);
    let violations = cache.verify_consistency(1).expect("verify");
    let scopes: Vec<&str> = violations.iter().map(|v| v.scope.as_str()).collect();
    assert_eq!(scopes, vec!["s", "ghost"], "{violations:?}");
}

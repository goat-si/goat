mod support;

use goat2_client_core::LogEvent;
use goat2_client_ffi::{
    CacheReadClass, CacheWriteClass, CacheWriteOp, ClientCoreEngine, ConversationCache,
    EngineConfig, IngestFrame, default_conversation_cache_config,
};
use std::path::Path;
use support::{ManualClock, command_output, cursor, log, scope};

fn wal_bytes(db: &Path) -> u64 {
    let mut wal = db.as_os_str().to_owned();
    wal.push("-wal");
    std::fs::metadata(wal).map_or(0, |meta| meta.len())
}

#[test]
fn the_conversation_cache_trim_empties_the_wal_and_never_opens_in_the_background() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("conversations.sqlite");
    let cache = ConversationCache::new(
        db.to_string_lossy().into_owned(),
        default_conversation_cache_config(),
    )
    .expect("new");
    // Never opened: nothing to trim, nothing opened for it.
    let report = cache.trim_memory();
    assert!(!report.ran);
    assert_eq!(cache.open_connection_count(), 0);
    assert!(!db.exists());

    let generation = cache.generation();
    for i in 0..30u64 {
        cache
            .write(
                generation,
                CacheWriteClass::Essential,
                CacheWriteOp::ReplaceBaseline {
                    scope: format!("s{i}"),
                    seq: i,
                    payload: vec![b'x'; 8 * 1024],
                },
            )
            .expect("write");
    }
    cache
        .load_scope(generation, CacheReadClass::Required, "s1".to_owned())
        .expect("read");
    assert!(wal_bytes(&db) > 0);
    let report = cache.trim_memory();
    assert!(report.ran);
    assert_eq!(report.closed_readers, 1);
    assert_eq!(report.wal_bytes_after, 0);
    assert_eq!(wal_bytes(&db), 0);
    let stats = cache.stats();
    assert_eq!(stats.wal_bytes, 0);
    assert!(stats.wal_truncations >= 1);
    assert_eq!(stats.open_connections, 1);

    // Background: the cache closes with a TRUNCATE checkpoint and a later trim does not reopen it.
    cache
        .write(
            generation,
            CacheWriteClass::Essential,
            CacheWriteOp::ReplaceBaseline {
                scope: "late".to_owned(),
                seq: 1,
                payload: b"y".to_vec(),
            },
        )
        .expect("write");
    let quiesce = cache.did_enter_background();
    assert_eq!(quiesce.open_connections_after, 0);
    assert!(quiesce.checkpoint.expect("checkpoint").complete);
    assert_eq!(wal_bytes(&db), 0);
    assert!(!cache.trim_memory().ran);
    assert_eq!(cache.open_connection_count(), 0);
}

fn run_frames(source: &str, chunks: usize) -> Vec<IngestFrame> {
    let mut frames = vec![
        cursor(source, "e1", 1),
        log(
            source,
            LogEvent::RunStarted {
                seq: 2,
                run_id: "r1".into(),
            },
        ),
    ];
    let chunk = "out\n".repeat(1_024);
    for i in 0..chunks {
        frames.push(command_output(
            source,
            "cmd",
            (i * chunk.len()) as u64,
            &chunk,
        ));
    }
    frames
}

#[test]
fn the_engine_trim_changes_nothing_a_reader_sees() {
    let trimmed =
        ClientCoreEngine::with_clock(EngineConfig::default(), Box::new(ManualClock::default()))
            .expect("engine");
    let plain =
        ClientCoreEngine::with_clock(EngineConfig::default(), Box::new(ManualClock::default()))
            .expect("engine");
    let s = scope("t");
    for engine in [&trimmed, &plain] {
        engine.open_scope(s.clone()).expect("open");
        for frames in run_frames("t", 40).chunks(16) {
            engine
                .ingest_batch(s.clone(), frames.to_vec())
                .expect("ingest");
        }
    }
    let report = trimmed.trim_memory().expect("trim");
    assert_eq!(report.scopes, 1);
    assert_eq!(
        report.pending_changes,
        plain.stats().expect("stats").pending_changes
    );
    assert_eq!(
        trimmed.drain_changes(u64::MAX).expect("drain"),
        plain.drain_changes(u64::MAX).expect("drain")
    );
    // Frames after the trim apply as they would without it.
    let more = vec![command_output("t", "cmd", 40 * 4 * 1_024, "tail")];
    for engine in [&trimmed, &plain] {
        engine
            .ingest_batch(s.clone(), more.clone())
            .expect("ingest");
    }
    assert_eq!(
        trimmed.drain_changes(u64::MAX).expect("drain"),
        plain.drain_changes(u64::MAX).expect("drain")
    );
}

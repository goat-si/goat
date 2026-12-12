//! Shared helpers for the goat2-client-cache integration tests.
#![allow(
    dead_code,
    reason = "each test binary uses a different subset of these helpers"
)]

use std::path::PathBuf;

use goat2_client_cache::{CacheConfig, CacheWrite, ClientCache, Delta};

pub fn open_cache(generation: u64) -> (tempfile::TempDir, PathBuf, ClientCache) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("cache.sqlite");
    let cache = ClientCache::open(&db, generation, CacheConfig::default()).expect("open cache");
    (dir, db, cache)
}

pub fn baseline(scope: &str, seq: u64, payload: &str) -> CacheWrite {
    CacheWrite::ReplaceBaseline {
        scope: scope.into(),
        seq,
        payload: payload.as_bytes().to_vec(),
    }
}

pub fn append(scope: &str, expected_cursor: u64, payloads: &[&str]) -> CacheWrite {
    CacheWrite::AppendDeltas {
        scope: scope.into(),
        expected_cursor,
        deltas: payloads
            .iter()
            .enumerate()
            .map(|(i, p)| Delta {
                seq: expected_cursor + 1 + i as u64,
                payload: p.as_bytes().to_vec(),
            })
            .collect(),
    }
}

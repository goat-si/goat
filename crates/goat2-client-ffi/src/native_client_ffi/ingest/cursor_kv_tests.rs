//! Stored cursors in chunks that a damaged database or a very large host makes too large to read.

use std::sync::Arc;

use serde_json::json;

use crate::cache::CacheWriteClass;
use crate::native_client_ffi::{
    FfiNativeClientError, NativeClientHandle, default_native_client_config,
};
use crate::shell_store_ffi::FfiCacheKvEntry;

use super::cursor_kv::{CURSOR_KV_CHUNK_BYTES, CURSOR_MAX_BYTES, push_cursor_chunk};

const NONCE: u64 = 0x42;

struct Fixture {
    handle: Arc<NativeClientHandle>,
    _dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("conversations.sqlite");
        let config = default_native_client_config(path.to_string_lossy().into_owned());
        Self {
            handle: NativeClientHandle::new(config).expect("handle"),
            _dir: dir,
        }
    }

    fn put(&self, key: String, value: Vec<u8>) {
        let cache = self.handle.conversation_cache();
        let entry = FfiCacheKvEntry {
            key,
            value,
            version: 2,
            updated_at_ms: 100,
            expires_at_ms: None,
        };
        cache
            .put_kv(cache.generation(), CacheWriteClass::Essential, entry)
            .expect("put");
    }

    fn put_manifest(&self, chunks: u32, total_bytes: usize) {
        let manifest = json!({ "chunked": true, "nonce": NONCE, "chunks": chunks, "total_bytes": total_bytes });
        self.put(
            "goat2:card_sync_cursor:3:env".into(),
            manifest.to_string().into_bytes(),
        );
    }

    fn put_chunk(&self, index: u32, value: Vec<u8>) {
        let key = format!("goat2:card_sync_cursor_chunk:3:env:{NONCE:016x}:{index:06}");
        self.put(key, value);
    }

    fn get(&self) -> Option<String> {
        self.handle.get_card_sync_cursor("env".into()).expect("get")
    }
}

#[test]
fn a_manifest_that_names_no_bytes_is_no_cursor() {
    let f = Fixture::new();
    f.put_manifest(1, 0);
    f.put_chunk(0, Vec::new());
    assert_eq!(f.get(), None);
}

#[test]
fn a_stored_cursor_over_the_cap_is_not_read() {
    let f = Fixture::new();
    let total = CURSOR_MAX_BYTES + 1;
    let chunks = total.div_ceil(CURSOR_KV_CHUNK_BYTES);
    for index in 0..chunks {
        let len = CURSOR_KV_CHUNK_BYTES.min(total - index * CURSOR_KV_CHUNK_BYTES);
        f.put_chunk(index as u32, vec![b'x'; len]);
    }
    f.put_manifest(chunks as u32, total);
    assert!(f.get().is_none());
}

#[test]
fn a_cursor_over_the_cap_is_refused_and_the_stored_one_stays() {
    let f = Fixture::new();
    let set = |cursor| f.handle.set_card_sync_cursor("env".into(), cursor);
    set("kept".into()).expect("small");
    let refused = set("x".repeat(CURSOR_MAX_BYTES + 1));
    assert!(matches!(
        refused,
        Err(FfiNativeClientError::InvalidInput { .. })
    ));
    assert_eq!(f.get().as_deref(), Some("kept"));
}

#[test]
fn a_cursor_of_many_chunks_is_read_whole() {
    let f = Fixture::new();
    // Every chunk differs, so a lost or swapped one shows.
    let cursor: String = (0..CURSOR_KV_CHUNK_BYTES * 20 / 8 + 3)
        .map(|n| format!("{n:08}"))
        .collect();
    f.handle
        .set_card_sync_cursor("env".into(), cursor.clone())
        .expect("set");
    assert!(f.get() == Some(cursor));
}

#[test]
fn chunks_that_do_not_match_their_manifest_are_no_cursor() {
    let f = Fixture::new();
    f.put_chunk(0, vec![b'x'; 1024 * 1024]);
    f.put_chunk(1, vec![b'x'; 10]);
    for (chunks, total) in [
        (1, 10),
        (2, CURSOR_KV_CHUNK_BYTES + 10),
        (u32::MAX, 1024 * 1024 + 10),
        (1, usize::MAX),
        (3, 3 * CURSOR_KV_CHUNK_BYTES),
    ] {
        f.put_manifest(chunks, total);
        assert!(f.get().is_none(), "{chunks} chunks, {total} bytes");
    }
}

#[test]
fn a_chunk_past_the_total_is_not_copied() {
    let mut out = b"abc".to_vec();
    assert!(push_cursor_chunk(&mut out, b"de", 5));
    assert!(!push_cursor_chunk(&mut out, &[b'x'; 4096], 5));
    assert_eq!(out, b"abcde");
}

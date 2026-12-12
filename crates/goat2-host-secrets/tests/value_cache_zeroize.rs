//! The 1Password process-start cache zeroes every value it lets go (P15-PR5): this test binary's
//! global allocator looks into every block freed while it watches and counts the ones that still hold
//! a marker value. A plain `String` holding the marker trips it (the control); reading through the
//! cache, hitting it, letting an entry expire and clearing it for a check must not.
//!
//! Freed blocks are read as bytes. Parts of a block that were never written hold whatever the
//! allocator left there, which can only make a match less likely, never more.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::SecretReference;
use goat2_host_secrets::one_password::{Run, RunFailure, VALUE_CACHE_TTL};
use goat2_host_secrets::{OnePasswordReader, ReadBudget, ReadOptions, ReferenceReader};

const MARKER: &[u8] = b"ZEROIZE-CANARY-7Hq2Lm9Xc4Vb";

static WATCHING: AtomicBool = AtomicBool::new(false);
static FOUND: AtomicUsize = AtomicUsize::new(0);

struct Scanning;

// SAFETY: every call forwards to the system allocator; dealloc only reads the block before freeing it.
unsafe impl GlobalAlloc for Scanning {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if WATCHING.load(Ordering::SeqCst) && (MARKER.len()..=1 << 20).contains(&layout.size()) {
            // SAFETY: the block is still allocated and `layout.size()` bytes long.
            let block = unsafe { std::slice::from_raw_parts(ptr, layout.size()) };
            if block.windows(MARKER.len()).any(|window| window == MARKER) {
                FOUND.fetch_add(1, Ordering::SeqCst);
            }
        }
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Scanning = Scanning;

/// `op` answering with the marker each time.
struct MarkerRun;

#[async_trait]
impl Run for MarkerRun {
    async fn run(&self, _program: &str, _args: &[String]) -> Result<Vec<u8>, ()> {
        Ok(MARKER.to_vec())
    }

    async fn run_within(
        &self,
        _program: &str,
        _args: &[String],
        _timeout: Duration,
    ) -> Result<Vec<u8>, RunFailure> {
        Ok(MARKER.to_vec())
    }
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn the_process_start_cache_frees_no_value_unzeroed() {
    WATCHING.store(true, Ordering::SeqCst);
    // Control: a value freed without zeroing is seen.
    drop(String::from_utf8(MARKER.to_vec()).unwrap());
    assert!(
        FOUND.swap(0, Ordering::SeqCst) >= 1,
        "the allocator sees an unzeroed value"
    );

    let reader = OnePasswordReader::with_run(
        HashMap::from([("1password".to_owned(), "account".to_owned())]),
        "op",
        Arc::new(MarkerRun),
    );
    let reference = SecretReference {
        provider: "1password".to_owned(),
        reference: "op://vault/item/field".to_owned(),
    };
    let start = ReadOptions {
        budget: ReadBudget::ProcessStart,
        ..ReadOptions::default()
    };
    let read = |options: ReadOptions| {
        let (reader, reference) = (&reader, &reference);
        async move { reader.read_with(reference, &options).await.unwrap() }
    };
    // Read and cache, hit the cache, let the entry expire and read again, then clear it as a check does.
    assert_eq!(read(start.clone()).await.expose().as_bytes(), MARKER);
    drop(read(start.clone()).await);
    tokio::time::advance(VALUE_CACHE_TTL).await;
    drop(read(start.clone()).await);
    reader.forget_cached_values();
    // An explicit fill bypasses the cache and is zeroed too.
    drop(read(ReadOptions::default()).await);
    drop(reader);
    WATCHING.store(false, Ordering::SeqCst);
    assert_eq!(
        FOUND.load(Ordering::SeqCst),
        0,
        "a block still holding the value was freed"
    );
}

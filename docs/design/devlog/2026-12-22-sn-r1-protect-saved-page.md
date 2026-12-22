# SN-R1: streamed text no longer replaces a saved thread page

## Goal

A thread that was open while a reply streamed still has its saved page on the next cold open. Both native apps need this
before they can show a saved thread before the network answers.

## Baseline & Audit Evidence

Baseline `51d82f5052` (`goat2`, 2026-12-22). Paths below are pinned to it.

- Observed: the regression test fails on the baseline. After three `text_append` frames, the saved page had been replaced by
  `{"isFinal":true,"itemId":"m-43","offset":10,"replace":false,"text":""}`.
- Cause, from reading code: `crates/goat2-client-ffi/src/native_client_ffi/ingest/mod.rs:271-286` queued each visible
  `text_append` as a baseline under `env:thread`. `ConversationCache::save_thread_baseline`
  (`crates/goat2-client-ffi/src/cache.rs:781`) stores the whole page under the same key. `ReplaceBaseline`
  (`crates/goat2-client-cache/src/store.rs:88`) replaces the row without comparing sequence numbers.
- Readers, from a repository search: iOS `LiveGoatCoreClient+ThreadHistoryPagination.swift` and Android
  `LiveGoatCoreClientOutboxSync.kt` and `LiveGoatCoreClientSurfaces.kt` parse the row as a whole page.
  `shell_store_methods/machine_cache.rs` only counts its bytes. No reader of the fragment format was found.

## Decisions

1. **Streaming does not write the thread baseline** (blueprint SN-R1). Live delivery to the visible thread is unchanged.
2. **`DbPersistWorker` is removed** (lane, approved by the coordinator). The fragment write was its only producer, so its
   thread, queue and lifecycle calls had no work left. This extended the lane to `pipeline/db_persist.rs`, `pipeline.rs`,
   `pipeline/inner.rs` and `lifecycle.rs`.
3. **The worker's sequence check goes with it** (lane). It only covered writes made through the worker. Pages saved by the
   apps never passed through it.
4. **Tests use real page saves** (lane). They now check that a page saved before suspension or shutdown can be read back, that
   a save while suspended is refused, and that delayed card writes land in order while a newer page stays in place.
5. **Two suspension tests wait until the write is stuck** (lane). The active count rises just before `BEGIN IMMEDIATE`. An
   interrupt that lands while SQLite starts that statement can end the write at once and really close the pool. Inferred:
   the old fragment write mostly hid this.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_rust_sn_r1_protect_saved_page` | lane Rust-SN-R1-ProtectSavedPage | this entry | the commit that adds this entry |

## Verification Proofs

Observed on Linux with `CARGO_INCREMENTAL=0`.

- `streaming_text_append_never_overwrites_saved_thread_page` on unmodified baseline production code: FAILED, as intended.
- The four tests that check stored pages, run against the baseline production code: all 4 FAILED. With the fix they pass.
- `cargo test -p goat2-client-ffi`: 552 passed, 0 failed, 0 ignored.
- `cargo clippy -p goat2-client-ffi --all-targets -- -D warnings` and `cargo fmt --all -- --check`: clean.
- `native_client_lifecycle` run 50 times with a busy loop on each of 4 cores and `RUST_TEST_THREADS=4`: 0 failed runs with
  the fix, 1 failed run on the baseline (`background_time_expiring_with_long_busy_timeout_bounds_wait_and_returns_unsafe`).
- `shutdown_ends_a_held_call_and_refuses_every_later_one` (`pen_pairing_ffi`) failed in the baseline run and in one earlier
  run with the fix, and passed in the final run. `2026-12-22-mobile-image-list-and-cache-clear.md` already records it as
  flaky.
- `scripts/disk-preflight.sh`: exit 1. Free disk was 208 GB, but the machine has no kache and no OpenSSL development files.
  The coordinator approved crate-scoped runs on it.
- Independent review of `d73f215fcd`: PASS, no P0, P1 or P2, three P3 notes. The follow-up commit only changes comments and
  this entry.

NOT RUN: `pnpm check:ratchets` (no `node_modules` in this worktree), native library builds, iOS and Android app tests, and
simulator or emulator checks.

## Open Gaps

- Both apps need rebuilt native libraries before users get this fix.
- P3 from the review: the saved page is the last page the app fetched. A reply streamed after that fetch is missing on a
  cold open until the network answers.
- P3 from the review: the ordering test checks only the final card title, so it would not notice a dropped older card write.
- A row already overwritten by a fragment stays that way until the app saves that thread's page again.
- `goat2-client-core` still builds `PersistDeltaDirective` for every `text_append`
  (`crates/goat2-client-core/src/pipeline/runtime/frames.rs:129`), and nothing in production reads it now. Removing it is a
  separate change to that crate.
- `save_thread_baseline` still accepts a page with a lower sequence number than the stored one. This was already so.

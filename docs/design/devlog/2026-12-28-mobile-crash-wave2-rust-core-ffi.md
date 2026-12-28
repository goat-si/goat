# Shared mobile crashes, wave 2: Rust core and UniFFI

## Goal

Damaged local data or an unusual message from a host no longer causes a panic, a wrong result or unbounded memory use in
seven places of `goat2-client-core` and `goat2-client-ffi` (2 P0, 5 P1), which the iOS and Android apps share.

## Baseline & Audit Evidence

Baseline: `0cfe3c90dc` (`origin/goat2`, 2026-12-28). The crash sweep reported the seven sites. Each was read again at the
baseline, and its regression test failed there before the fix (observed).

| Finding | Where | Seen on the baseline |
|---|---|---|
| R-P0-1 | `bot_session/approvals.rs:332` | `user-provided comparison function does not correctly implement a total order` |
| R-P0-2 | `bot_session/store_ingest.rs:360` | the same panic through `thread_event_batch` |
| R-P1-1 | `native_client_ffi/ingest/cursor_kv.rs:214` | a cursor over 64 MiB was read whole, and a manifest of 0 bytes gave an empty cursor |
| R-P1-2 | `pen_sleep_ffi.rs:282` | `Cannot start a runtime from within a runtime`, returned as `Fatal` |
| R-P1-3 | `artifacts/cache_rows.rs:324` | `attempt to add with overflow` |
| R-P1-4 | `project_sections/name_order.rs:42` | `attempt to multiply with overflow` |
| R-P1-5 | `thread_groups/list_fill.rs:224` | `attempt to add with overflow` |

The overflow panics are from the test profile. Release builds have no overflow checks, so there the numbers wrap and give a
wrong order, a wrong eviction or a wrong read limit (inferred from `Cargo.toml`). The two P0 panics and the runtime panic do
not depend on the profile.

## Decisions

1. **One order for log lines.** A line without a `seq` takes the highest `seq` before it, and lines of one place stay in the
   order they came. This is the old order wherever the old comparison had one. Both callers use `in_seq_order`.
2. **The cursor cap is 64 MiB, for writing too.** The reported fix named the read side only. A cursor that is stored but never
   read back would make every start sync all cards again, so a larger one is refused and the stored one stays. The test cursor
   of 10,000 cards is about 1.2 MiB.
3. **A cursor manifest must fit its own size.** The number of chunks has to follow from the total, and 8 chunks are read at a
   time, so a damaged manifest does not load many rows.
4. **Artifact texts are added up again after each eviction.** With a saturated sum and `saturating_sub`, one eviction brings the
   sum to 0 and the next impossible size stays.
5. **Accents saturate.** Two names that differ only after the fourth accent of one letter can count as the same.
6. **Sleep relay calls are refused on every thread of a Tokio runtime**, as in the other FFI services. That includes its
   blocking pool, where the call worked before. The review found no caller there.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/mobile-crash-sweep-wave2-rust-core-ffi` | WAVE2-BATCH-R-RUST-CORE-FFI | the seven files above and their tests | the commit that adds this entry (2026-12-28) |

## Verification Proofs

- `cargo test --locked -p goat2-client-core -p goat2-client-ffi --no-fail-fast` -> 1767 passed, 0 failed, 0 ignored, on
  the source of the commit that adds this entry.
- Independent review of the first version (`e1bd795875`, Opus, high effort): no P0 or P1, six P3 notes. The wording notes are
  corrected in this commit.
- The other checks are listed in the pull request body.
- Two cursor tests also pass on the baseline and guard behaviour that must stay: a cursor of many chunks is read whole, and
  chunks that do not match their manifest are no cursor. No test fails when only the page size of 8 chunks is changed.

NOT RUN: iOS and Android builds, a simulator or an emulator, and the tests in a release build.

## Open Gaps

- The app logs a refused cursor on iOS and ignores it on Android. Both then start from the older stored cursor.
- A cursor over 4 MiB is read in several queries. When another call replaces it between two of them, the read finds no
  cursor and the cards are synced again from the start. It never mixes two cursors, because the keys carry a nonce.

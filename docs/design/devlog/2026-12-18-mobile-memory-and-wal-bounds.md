# Mobile memory and SQLite WAL bounds (conversation cache, host card cache, native bridges)

## Goal

The phone keeps its SQLite files and its native memory bounded: the conversation cache's `-wal` never grows past
`journal_size_limit` between writes and is empty after the app goes to the background or gets a memory warning; the
host's remote card cache commits one transaction per peer change and keeps its own WAL bounded; Swift and Kotlin
memory warnings reach Rust directly; no native bridge keeps its Rust engine alive through a listener cycle; and a
parent's child cards can be counted and paged without copying the whole list across UniFFI.

## Baseline & Audit Evidence

Baseline: `goat2` at `63f13bd116` (2026-12-18).

Reported (the owner, measured on a physical iPhone 15 Pro Max and a live macOS host, 2026-12-18):

- `conversations.sqlite` 4.38 MB (39 scopes, 0 deltas) beside a 234.19 MB `-wal`; the `-wal` grew another 1.1 MB in
  6 idle minutes.
- The app reached 1.79 GiB physical memory (1.69 GiB dirty) with 15 jetsam kills in two days.
- Host `remote_cards.sqlite` 30 MB with a 5.3 MB `-wal`.
- One parent listed 1,344 child cards, all copied on every `CardIndexes::child_cards` read.

Inferred from reading code at `63f13bd116`:

- `crates/goat2-client-cache/src/connection.rs`: `SQLITE_FCNTL_PERSIST_WAL` plus `wal_autocheckpoint = 0`; the writer
  ran only PASSIVE checkpoints (every 128 commits and at close). PASSIVE never shrinks the persisted file; SQLite cuts it
  to `journal_size_limit` only when a later write can restart the log, which a large write or a pinned reader prevents.
- `apps/mobile/modules/goat-pen-rs/ios/GoatClientCoreBridge.swift`: the bridge held its `ClientCoreEngine` and
  subscribed itself as the engine's listeners, and the engine holds listeners strongly.
- No iOS memory-warning observer and no Android `onTrimMemory` reached Rust.
- `crates/goat2-host-mesh/src/remote_card_mirror.rs`: each peer delta ran three separate `synchronous = FULL`
  transactions (delta, machine name, eviction).
- `crates/goat2-mobile-transport/src/svc/tunnel_v2/link.rs`: an unbounded FIFO for OPEN/CLOSE/control frames.

Observed (local tests): identical baseline rewrites already add 0 WAL bytes (SQLite skips unchanged records,
`rewriting_an_identical_baseline_adds_no_wal_frames` passes on the baseline), and
`packages/client-runtime/src/goat2/threadMethod.ts` already skips unchanged cursors and saves at most every 15 s. The
idle growth is full-baseline saves whose cursor really advanced; each save rewrites the whole encoded baseline.

## Decisions

- TRUNCATE checkpoints run with no busy handler, so a reader in another process makes them report busy at once
  instead of stalling writes; the close checkpoint is TRUNCATE (readers are closed first). Close waits for the writer
  only until the drain deadline, then cancels and interrupts it (review P1).
- `auto_vacuum = INCREMENTAL` only for brand-new files: on an existing file the pragma takes a write lock, and converting
  an older file needs a whole-file VACUUM that no suspension deadline bounds. Existing files keep NONE.
- Moving thread persistence from full baselines to delta appends lives in `packages/client-runtime` and is left out.
- The owner approved additive methods in `crates/goat2-client-core` (paging, summary, `shrink_to_fit`).
- Engine trims change nothing a reader sees (no scope is removed): production engines hold only route-opened scopes,
  which unrouting already removes.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/3f76a008` | this lane | everything above | see the PR (2026-12-18) |

## Verification Proofs

On the branch tip (macOS, 2026-12-18):

- `cargo test -p goat2-client-cache`: `tests/wal_bounds.rs` 9 passed; three failed on `63f13bd116` (1.85 MB WAL with
  a 64 KiB limit, 190 KB left after quiesce, 569 KB after a pinned reader let go). `a_zero_budget_quiesce_never_waits_`
  `for_a_post_commit_checkpoint` waited 10.0 s with the previous close and passes now.
  `reopening_while_another_process_holds_the_write_lock_still_reads` failed with "database is locked" before the
  new-file-only `auto_vacuum` and passes now.
- `cargo test -p goat2-thread-store` hygiene tests: one maintenance pass frees every free page (244 -> 243 before)
  and a pinned reader no longer delays a peer write (5.3 s before).
- `cargo test -p goat2-client-core --test indexes_paging`, `cargo test -p goat2-client-ffi --test memory_trim`: pass.
- `cargo test --no-fail-fast` for goat2-thread-store, goat2-host-mesh, goat2-client-cache, goat2-client-core,
  goat2-client-ffi, goat2-mobile-transport; `cargo clippy --all-targets -- -D warnings` for the same crates;
  `cargo fmt --check`; `python3 scripts/check-layers.py` (metadata and `--manifests`); `node scripts/check-discipline.ts`.
- `apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --check`: Swift 6 smoke passes, including
  `memoryTrimSmoke`; with the bridge subscribing itself again it fails at "a bridge dropped without close() is freed".
- `apps/mobile/modules/goat-pen-rs/scripts/test-kotlin-ffi.sh` (JDK 21 and kotlinc 2.1.20 from a scratch folder):
  647 conformance checks, 0 failures; `GoatMemoryTrimMain` ok (a dropped Kotlin bridge is collected and its change
  listener unsubscribes itself; engine, socket and cache trims).
- JUnit 4 (same scratch JDK): `WeakForwarderTest`, `MemoryTrimDispatcherTest`, `PendingChipDownloadsTest`: OK (3 tests).
- `pnpm check:ratchets`: exit 0. `git diff --check`: clean.

NOT RUN: Gradle builds and Android unit tests of the Expo modules (no Android SDK on the build machines reached);
`GoatPenRsModule.kt`, `GoatConversationCacheModule.kt`, `GoatChipIcons.kt`, `GoatComposerEditorModule.kt` and the feed
changes are not compiled. NOT RUN: a device run of the memory-warning paths.

## Open Gaps

1. Android Expo module code is uncompiled here: build it in an Android toolchain before release.
2. `tunnel_v2/link.rs`: senders woken by the overflow cancel can see the link end before the reader publishes 4408
   (reporting order only).
3. No production native owner of `CardIndexes` yet: the pager and summary are ready for the feed to adopt.
4. `GoatChipIcons` evicts displayed icons on pressure; they reload on the next bind, not at once.
5. Thread baselines are still saved whole; delta appends would cut write volume (packages/client-runtime).
6. Review P2 (fix forward): a Kotlin bridge collected without `close()` unsubscribes only on the engine's next callback;
   until then a new change listener is refused, and the frame that triggers the cleanup was already taken from
   JavaScript. A `java.lang.ref.Cleaner` (API 33+) or an owner that always closes would remove the window.
7. Review P2 (fix forward): a close checkpoint cut short at the deadline is reported with `deadline_expired = false`, and
   an interrupt cannot preempt a filesystem sync already in progress inside SQLite.

# P12-15: conversation cache over UniFFI, native suspension lifecycle, `mobile.conversationCache`

Lane: PRD Part 12, P12-15 (PABCD loop). Base: `origin/goat2` @ `77c709d45c` (P12-10 #5473 cache crate, P12-8 #5476
facade, P12-9 #5508 native ingress landed). Class: **C4** (new FFI contract, persisted user data and its clearing, the
app's suspension lifecycle on both platforms, an Android dependency added to goat-pen). Merge authority: none (Ready PR).

## Goal

`crates/goat2-client-cache` reachable from Swift and Kotlin through the one UniFFI library, driven by the iOS and Android
app lifecycle so that no SQLite connection, transaction or file lock survives into a suspended app, and wired behind
`mobile.conversationCache` (`"off"` by default) as the store for thread baselines. With `"off"` nothing about the app
changes: no participant registers, no Rust SQLite file is created or opened, the hooks do nothing.

## Facts this plan rests on (observed at the base)

- `goat-pen-rs` (Swift/Kotlin side of the FFI) is still not linked into the app: no `expo-module.config.json`, and no
  build Mac has the iOS or Android Rust targets (owner-only toolchain installs). P12-9 therefore put its seam in an
  autolinked module (`NativeFrameIngress` in goat-pen) that goat-pen-rs joins. This slice uses the same pattern.
- Conversation hydration on the phone is `Goat2ThreadCursorPersistence` (`packages/client-runtime/src/goat2/threadMethod.ts`):
  `loadBaseline` / `loadCursor` when a thread subscription starts, `saveBaseline` / `saveCursor` throttled every 15 s
  and on the background flush; promises are accepted. Mobile installs `mobileGoat2ThreadCursorPersistence`
  (`apps/mobile/src/connection/runtime.ts`), a sync KV on the JS thread with an LRU byte budget
  (`thread-baseline-retention.ts`). The cursor travels inside the baseline (`{cursor, state}`), and resubscribing from
  it is the existing server catch-up.
- iOS lifecycle hooks: `GoatBackgroundGraceSubscriber` (willResignActive starts a 5 s task; didBecomeActive ends it) and
  `GoatBackgroundQuiesceModule` (didEnterBackground / willEnterForeground observers), both in goat-native-controls.
  Android: `GoatPenModule` `OnActivityEntersBackground` / `OnActivityEntersForeground` (host pause / resume);
  `androidx.lifecycle:lifecycle-process:2.9.3` is already in the app through goat-agent-notifications.
- The freeze guard (`apps/mobile/src/freezeGuard.test.ts`) lists every native entry point with its thread and bans
  semaphores, latches and main-queue sync in module sources.

## Plan

### 1. Rust facade: `crates/goat2-client-ffi/src/cache.rs`

- Dependency `goat2-client-cache` (layer 0) from the facade (layer 1); root workspace dependency entry.
- `ConversationCache` object. `new(path, config)` does no I/O. The facade owns the lifecycle generation (u64, starts at 1)
  and a small pure driver: `will_resign_active`, `did_enter_background`, `background_time_expiring`,
  `will_enter_foreground`, `did_become_active`. Rule (crate README): bump the generation **once per return to the
  foreground**: `will_enter_foreground` after a background, otherwise `did_become_active` after a resign. Android sends
  the same five calls (host pause, process stop, process start, host resume).
- The `ClientCache` opens lazily on the first admitted work and **never while the driver is in the background**
  (`Suspended`, no file created). Opening during a resign pauses it at once. Work methods take the generation the work
  began under (`generation()` when the native queue accepted it): `replace_baseline`, `append_deltas`, `remove_scope`,
  `write_batch`, `load_scope`, `list_scopes`, `verify_consistency`. Health: `phase`, `stats` (open connections,
  transactions, close failures, opened), `open_connection_count`, `active_transaction_count`. `shutdown()` quiesces with
  deadline 0 and refuses later work.
- `did_enter_background` = `quiesce_and_close(g, drain_budget_ms)` (default **20 ms**: admitted writes are bounded by the
  crate to p99 <= 20 ms; queued ones are cancelled at the deadline). `background_time_expiring` = `quiesce_and_close(g, 0)`
  (joins and shortens a running drain).
- Locking: the facade mutex covers only the driver, the lazy open and the non-blocking crate calls `pause_writes` /
  `resume_writes` (so a bumped generation and the crate epoch move together). It is never held across a drain, a write
  or a read; the expiration call never waits behind the drain.
- Records and errors are facade types (`CachePhase`, `CacheWriteClass`, `CacheReadClass`, `CacheWriteOp`,
  `CachedScope`, `CachedDelta`, `CacheWriteReceipt`, `CacheQuiesceReport`, `CacheResume`, `ConversationCacheStats`,
  `ConversationCacheError`) with exhaustive `match` conversions, so a crate change fails this build.

### 2. Bindings and the Swift 6 smoke test

`generate-bindings.sh --check` also compiles `goat-native-controls/ios/NativeSuspension.swift` and
`goat-pen-rs/ios/GoatConversationCacheHost.swift`; `SmokeMain.swift` runs 50 resign/background/foreground cycles
through `NativeSuspension` with a fake background-task runner and checks the task ends only after the host reports 0
open connections, the expiration path, protection attributes and a write/read round trip across cycles.

### 3. iOS

- `goat-native-controls/ios/NativeSuspension.swift` (Foundation only): participant registry, current app state (replayed
  to a participant that registers late, so a cache opened during a background launch stays closed), one serial queue for
  lifecycle calls, and the background task: begun at didEnterBackground only when a participant exists, ended only when
  every participant reports quiescent (0 connections), or by the expiration handler after the deadline-0 close.
- `GoatBackgroundGraceSubscriber`: launch state, willResignActive, didBecomeActive, and its task's expiration ->
  `backgroundTimeExpiring`. `GoatBackgroundQuiesceModule`: didEnterBackground (with the task runner) and
  willEnterForeground.
- `goat-pen-rs/ios/GoatConversationCacheHost.swift` (no Expo import): directory in Application Support with
  `FileProtectionType.completeUntilFirstUserAuthentication` on the directory and on any existing db, -wal and -shm (new
  files inherit the directory's class), excluded from backup; the facade object; its own serial work queue; joins
  `NativeSuspension`. `GoatConversationCacheModule.swift`: thin Expo module (`start`, `loadBaseline`, `saveBaseline`,
  `removeScopes`, `clear`, `status`) on that queue. Not autolinked (goat-pen-rs stays unlinked).

### 4. Android

- `goat-pen/android/.../NativeSuspension.kt` (twin, no background task) + JVM unit test. `GoatPenModule`: host pause ->
  `willResignActive`, host resume -> `didBecomeActive`, a `ProcessLifecycleOwner` observer added on the main thread in
  `OnCreate` and removed in `OnDestroy`: `ON_STOP` -> `didEnterBackground`, `ON_START` -> `willEnterForeground`.
  `build.gradle`: `androidx.lifecycle:lifecycle-process:2.9.3` (the version the app already resolves).
- `goat-pen-rs/android/.../GoatConversationCacheHost.kt` (`noBackupFilesDir`) + `GoatConversationCacheModule.kt`.

### 5. TypeScript

- `apps/mobile/src/connection/conversation-cache.ts`: `requireOptionalNativeModule("GoatConversationCache")` (called
  only when the flag is `"on"`), and a `Goat2ThreadCursorPersistence` over it: scope `JSON.stringify([env, thread])`,
  baseline = the same encoded `{cursor, state}` the KV path stores, seq = `cursor.seq`, same 256 KiB per-thread cap and the
  same LRU retention (separate index key). Writes are `optional` while AppState is `active`, `essential` otherwise (the
  background flush). A write refused for a lifecycle reason (paused, suspended, stale generation, interrupted, busy) is
  kept as the thread's pending latest baseline and written again on the next `active` and the next background flush.
  `loadCursor` returns null (the cursor is inside the baseline); a load that fails returns no baseline, so the thread
  subscribes from the host as it does on a cold start.
- `runtime.ts`: one lazy selector: on first use, `"on"` and the module present -> the cache persistence, else the existing
  KV persistence unchanged. "Clear all client caches" / an environment's clear also clear the cache.
- Settings, Storage on this device: a "Conversation cache" switch (`setPart12FlagOverride`, applies at next launch) with
  this launch's state; shown only in builds that contain the native module, so no shipped build shows a dead control.
  Strings in all 9 locales.

### 6. Docs

This devlog, crate README hook table (who calls what now), goat-pen-rs README, `docs/structure/40_deps.md`.

## Acceptance criteria and the commands that prove them

| # | Criterion | Proof |
|---|---|---|
| 1 | Facade lifecycle: one bump per return, lazy open, never opens in background, stale work refused | `cargo test -p goat2-client-ffi --test conversation_cache` (RED first) |
| 2 | 50 cycles: 0 connections, 0 transactions, no fd and no lock (child `F_GETLK` on db/-wal/-shm, positive control) at every QUIESCENT point; every acknowledged write present after resume; consistency clean | same suite, `fifty_suspend_resume_cycles...` |
| 3 | Crate suites still green | `cargo test -p goat2-client-cache` |
| 4 | Bindings deterministic, Swift 6 smoke incl. NativeSuspension + host | `generate-bindings.sh --check` |
| 5 | iOS NativeSuspension: task ends only after quiescent, expiration path, late registration | Swift smoke + `goat-pen/tests/swift`-style run |
| 6 | Android twin logic | `NativeSuspensionTest.kt` (NOT RUN here if no JDK) + `android-lifecycle.test.ts` source wiring |
| 7 | Flag off: no native lookup, KV persistence unchanged; flag on: cache persistence, pending retry on resume, LRU, clears | `vp test` of `conversation-cache.test.ts`, `part12Flags`, settings screen test |
| 8 | Gates | `cargo fmt --all --check`, `cargo clippy --locked -p goat2-client-cache -p goat2-client-ffi --all-targets -- -D warnings`, `python3 scripts/check-layers.py --manifests`, `pnpm check:i18n`, `pnpm check:ratchets`, `pnpm check:frontend --changed origin/goat2`, `node scripts/check-discipline.ts origin/goat2 HEAD`, `node scripts/check-surface-parity.ts`, mobile typecheck, freezeGuard + touched mobile suites |
| 9 | Size | host arm64 `release-mobile` cdylib before/after |

## Risks recorded for the linking slice

- The bundled SQLite in `libsqlite3-sys` exports unprefixed `sqlite3_*` symbols; the app also links SQLite through
  expo-sqlite. The linking slice must check the final link for duplicate or mixed SQLite symbols.
- Until goat-pen-rs is linked, `"on"` finds no native module and keeps the KV path; the Settings switch does not render.

## Audit (A gate)

Grok 4.7 (codex, xhigh), plan review at `1bb040d7e6`: **GO-with-fixes**, three P1 and three P2. All taken:

| finding | resolution |
|---|---|
| P1-1 expiration must join with the background generation, never close a reopened cache | `background_time_expiring` acts only while the driver is backgrounded and uses that generation; after a return it reports `Stale` and closes nothing (`an_expiration_after_the_return_closes_nothing`, RED by mutation below) |
| P1-2 no deadline-0 close on the main thread; no semaphores or `main.sync` (freeze guard) | the iOS expiration handler only enqueues on `NativeSuspension`'s serial lifecycle queue, after the drain; the task ends with `endQueue.async` (main in the app) once every participant reports 0 connections, or after the expiration close. Android posts every lifecycle call to `NativeSuspension`'s own thread and has no expiration call |
| P1-3 the JS flush can lose or resurrect a baseline (`threadMethod.ts` marks a cursor persisted before the promise settles) | the adapter owns the retry: newest pending baseline per thread; a lifecycle refusal while `active` is written once more at once (a return moved the generation), otherwise it waits for the next `active` or background flush; a pending baseline is what a load returns; `saveBaseline(null)`, an oversized baseline, an LRU eviction and both clears drop the pending write and `RemoveScope`, and also drop the KV copy so a miss cannot bring it back. Every module entry runs on the module's own serial queue and is in `freezeGuard.test.ts` |
| P2 refused optional work during a resign must not open the file | `cache_for` refuses it before `ClientCache::open` (`a_cache_first_used_during_a_resign_starts_paused`) |
| P2 protection class before any file exists, also on existing files | the host's initializer prepares the directory (class + backup exclusion) and sets the class on db/-wal/-shm that exist; the Swift smoke test asserts the class on all three after the first open |
| P2 no KV migration | first taken as a KV fallback on a miss; removed in C-gate round 1 (it could bring back a cleared baseline): the first "on" launch opens each thread without a baseline, and a later "off" launch resumes from the older KV baseline, which the host catches up |

## Build

| commit | layer |
|---|---|
| `ce6adae11f` | Rust facade `crates/goat2-client-ffi/src/cache.rs`, `tests/conversation_cache.rs` (11), `tests/conversation_cache_cycles.rs` (50 cycles, child lock probe, another process holding the write lock) |
| `eee6f9821b` | iOS: `NativeSuspension.swift`, the two hooks, `GoatConversationCacheHost.swift`, `GoatConversationCacheModule.swift`, Swift 6 smoke (`ConversationCacheSmoke.swift`), `generate-bindings.sh` |
| `f2353fa4c5` | Android: `NativeSuspension.kt` (+ JVM test), `GoatPenModule` on `ProcessLifecycleOwner`, lifecycle-process 2.9.3, the goat-pen-rs host and module; facade `close` renamed `shutdown` (UniFFI Kotlin objects already implement `AutoCloseable.close(): Unit`), `class` parameters renamed `kind` |
| `84b2588b7d` | TS: `conversation-cache.ts` (+ tests), `runtime.ts` launch selection, Clear cache, Settings section in 9 locales, freeze guard entries, lifecycle source tests, docs |

Decisions made while building:

- Android follows `ProcessLifecycleOwner` for all four calls (ON_PAUSE, ON_STOP, ON_START, ON_RESUME), not the module's host pause/resume: a new observer gets the current state replayed, so a module created after the first resume still starts in the right state. A process starts in the background state until ON_START.
- The "off" path stays synchronous and import-free: `runtime.ts` reads the frozen flag on the first thread persistence call; only "on" loads `expo` through `lazyNativeModules.loadExpo()` to look up `GoatConversationCache` (first attempt imported `expo` at module load and broke five Node suites on `__DEV__`).
- The Settings switch renders only when the native module is in the build. goat-pen-rs is still unlinked, so today's builds show no switch and never open the Rust SQLite file.
- `generate-bindings.sh` builds the host library with `strip = "none"`: Cargo's `strip -S` (the default with `debug = false`) left this library's string pool 4-byte aligned and ld-prime refused to link the smoke test ("mis-aligned LINKEDIT string pool"). No debug info, no `.dSYM`.

## Verification (juns-Mac-Studio, macOS, Rust 1.95, Swift 6.4, Node 26.12.1) on `d0d6ade059`

RED -> GREEN: both facade suites failed to compile before `cache.rs` existed (unresolved `ConversationCache`, `CachePhase`, ...). Mutations, each run then reverted:

| mutation | failing test |
|---|---|
| `did_become_active` bumps after a foreground bump too | `the_generation_moves_once_per_return_to_the_foreground` |
| open allowed while backgrounded | `a_cache_never_opens_in_the_background` |
| background pauses instead of closing | `fifty_suspension_cycles_hold_no_lock_and_lose_no_acknowledged_write` |
| expiration closes when not backgrounded | `an_expiration_after_the_return_closes_nothing` |

- `cargo test -p goat2-client-ffi`: every binary passes (facade 11, cycles 3 incl. the two child roles, bindgen, contract, raw ingress, card indexes, snapshot). `cargo test --locked -p goat2-client-cache`: passes (its own 50-cycle suite included).
- Load proof (AGENTS.md fake-child rule): 50 runs of the cycles test, 4 parallel copies, `RUST_TEST_THREADS=4`, 4 busy loops (cores/4 on a 16-core Mac at load ~9 from other lanes, so no busy loop on every core): 50 passed, 0 failed, 14 s.
- `cargo fmt --all --check`, `cargo clippy --locked -p goat2-client-cache -p goat2-client-ffi --all-targets -- -D warnings`: clean. `python3 scripts/check-layers.py --manifests`: ok, 61 crates, 0 violations.
- `apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --check`: deterministic; 80 engine and 68 conversation cache exports; Swift 6 smoke passes, including 50 resign/background/foreground cycles through `NativeSuspension` with the background task ended only at 0 connections, the expiration path, a background launch that opens nothing, and `completeUntilFirstUserAuthentication` on the directory, db, -wal and -shm.
- Mobile: `tsc --noEmit` exit 0; `vp test run` of every `src/*.test.ts(x)` guard (freeze, startup graph, Hermes, React Compiler, color classes), `src/connection`, `src/perf`, `src/state`, `src/features/settings`, `src/features/diagnostics`, `src/i18n`, `src/persistence`, `src/native` and `modules`: 262 files, 3884 passed, 1 skipped.
- `pnpm check:ratchets`: exit 0 (`mobile-unsafe-dynamic-imports` 1 / 1). `pnpm check:frontend --changed origin/goat2`: ok. `pnpm check:i18n`: 0 missing, 0 problems. `node scripts/check-surface-parity.ts`: 0 findings. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

Size (host arm64, `release-mobile`): cdylib 1,631,576 -> 3,167,400 bytes (+1,535,824, the bundled SQLite; 2,446,440 after `strip -x`); staticlib 28,849,072 -> 32,812,304 bytes. The cdylib exports no `sqlite3_*` symbol; the staticlib does (`_sqlite3_open_v2`, `_sqlite3_close`, ...), which is the linking slice's collision check against expo-sqlite.

NOT RUN: Kotlin compile of NativeSuspension.kt, GoatPenModule.kt and the goat-pen-rs Kotlin, and `NativeSuspensionTest.kt` (no JDK on this Mac); covered here only by `android-lifecycle.test.ts` source checks.
NOT RUN: Expo glue compile of `GoatBackgroundGraceSubscriber`, `GoatBackgroundQuiesceModule` (UIKit + ExpoModulesCore; compiled by the coordinator's iOS Simulator build of the head) and of `GoatConversationCacheModule` (goat-pen-rs is not linked).
NOT RUN: iOS and Android Rust target builds and an app build with goat-pen-rs linked (targets are owner-only installs), so no device or TestFlight suspension run: the switch stays hidden until the linking slice.

## Post-build review (C gate), round 1 on `ef28bf8be8`

Grok 4.7 (codex, xhigh): **CHANGES**, two P1. Opus 5.5 (codex, xhigh): **APPROVE**, no P0/P1; its three P2 are the same two issues plus the Android teardown crash. Fixed in `293e6aac0a`:

| finding | resolution |
|---|---|
| P1 (both) a participant registered late (background launch, started while resigning) caught up asynchronously, so a save on the module queue could open SQLite in the background with no task | `NativeSuspension.register` (Swift and Kotlin) applies the current state synchronously under its lock before it returns; the participant is new and unopened, so the call is instant. RED -> GREEN: the Swift smoke now registers with a held lifecycle queue and saves at once; with the old asynchronous catch-up it fails "a background launch admits nothing" (the first version of this check passed with the bug because the async catch-up usually won the race). Kotlin: `registerCatchesUpBeforeItReturnsWithoutTheLifecycleThread` (executor that never runs) |
| P1 (both) clears and a refused removal could bring a baseline back (KV fallback after a clear; a removal refused for a lifecycle reason was forgotten) | the KV fallback is gone: the first "on" launch opens each thread without a baseline and the host sends it whole. Removals are pending tombstones until the cache confirms them; a load of a tombstoned thread answers no baseline; `flushPending` retries them. A failed clear (all or one environment) hides everything it covered until its retry on the next flush succeeds. Tests: refused removal, save after a refused removal, failed clear-all and clear-environment |
| P2 (Opus) Android teardown: `destroy()` after `shutdown()`, and an uncaught throw on the lifecycle thread kills the process | no `destroy()`; every participant call on Android's lifecycle thread is guarded and reported (`aThrowingParticipantIsReportedAndTheOthersStillRun`) |
| P2 (Grok) teardown unregistered before closing | both modules shut the cache down first, then unregister |
| P2 (Grok) backup exclusion only on the directory | set on db, -wal and -shm too (smoke asserts it after a return) |
| P2 (Grok) `loadCursor` null with a KV fallback ahead of its baseline | moot: no KV fallback |
| P3 facade docs (lazy open under the mutex; expiration runs after the drain on iOS; hosts stamp each call) | `cache.rs` module docs corrected |
| P3 (Opus) close failures discarded | the hosts log a `CloseFailed` report or one that leaves connections open |
| P3 (Opus) `create` throwing rejects every persistence call | `selectThreadPersistence` falls back to the KV persistence (test) |
| P3 (Opus) `strip = "none"` keeps a second dev dependency graph | kept: disk only (kache clones), no debug info; linking the smoke statically instead pulls in a deployment-target mismatch between the bundled `sqlite3.o` and swiftc's target that depends on each machine's SDK |

Re-verified on `293e6aac0a`: `cargo fmt --all --check`, clippy (`-D warnings`), `cargo test --locked -p goat2-client-ffi -p goat2-client-cache` (all binaries), check-layers, discipline 0, surface parity 0, `pnpm check:i18n` 0 problems, `pnpm check:ratchets` exit 0, `pnpm check:frontend --changed origin/goat2` ok, mobile `tsc --noEmit` exit 0, `generate-bindings.sh --check` (Swift 6 smoke) passes. Mobile affected set: 262 files, 3887 passed, 1 skipped, 1 failed: `SettingsMemoryRouteScreen.goat2.test.tsx` "keeps a background failure for manual retry when Memory reopens", a file this branch does not touch; it passed in the run on `84b2588b7d` and 5 of 5 times alone on `293e6aac0a`, so it is a timing-sensitive test under the parallel run (not changed here).

## Post-build review (C gate), round 2 on `ea848f5db3`

Grok 4.7 (continued, xhigh): **APPROVE**. Both P1 confirmed fixed (synchronous catch-up under the registry lock on both platforms, no lost or duplicated event for a participant registered next to a hook; tombstones, no KV fallback, failed clears hidden until retried). P3 taken in the same head as this note:

- iOS marks db/-wal/-shm (class and backup exclusion) at the end of every `didEnterBackground` too, so files created since the last return are marked before the app can be suspended (smoke asserts it after the first background).
- Android `register` leaves a participant unregistered when its catch-up call throws (`aParticipantWhoseCatchUpThrowsIsNotRegistered`).

Fix-forward (not done): a failed clear is remembered in memory only, so if the app is killed before the next flush retries it, the next launch can load what that clear should have removed. A clear runs from Settings while the app is in the foreground, where the cache admits it.

NOT RUN (unchanged): Kotlin compile and the JVM tests, including the two added in the fix rounds (no JDK here).

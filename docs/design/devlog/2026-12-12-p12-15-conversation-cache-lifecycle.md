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

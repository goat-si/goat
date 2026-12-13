# Mobile: Android native feed catch-up & warm-resume audit (ResumeFreeze-L1-Android)

## Goal
Achieve full Android native parity with iOS PR #5958 (`ResumeFreeze-L1`) so returning to GOAT Mobile on Android
never stalls the main thread or JS thread in native Kotlin code:
1. Eliminate `O(ops * rows)` per-op re-indexing in Android `FeedModel.kt`, unnecessary per-streaming-batch
   `HashMap(positions)` / `oldPositions` / `Work.diff` scans, `O(rows^2)` reset set construction, and
   `RecyclerView` stable-id / kind-change / uncoalesced-range pitfalls in `GoatThreadFeedView.kt`.
2. Audit every Android native module under `apps/mobile/modules/**/android/` for main-thread synchronous locks,
   waits, blocking SQLite/WAL reopens, or synchronous Pen/Go/Rust teardown/rebind on warm resume, and fix any
   main-thread lock contention found (`BackgroundQuiesce.kt`).
3. Verify with real Gradle/Robolectric + Kotlin unit tests on `lidge`, including RED->GREEN regressions and
   before/after 3,000-row catch-up, streaming, and reset measurements.

## Scope & Classification
- **Class:** C2/C3 (Android native modules & Kotlin tests; strictly disjoint from iOS PR #5958, L2, and L3).
- **Write scope:**
  - `apps/mobile/modules/goat-thread-feed/android/src/main/java/expo/modules/goatthreadfeed/FeedModel.kt`
  - `apps/mobile/modules/goat-thread-feed/android/src/main/java/expo/modules/goatthreadfeed/GoatThreadFeedView.kt`
  - `apps/mobile/modules/goat-thread-feed/android/src/test/java/expo/modules/goatthreadfeed/GoatThreadFeedViewTest.kt`
  - `apps/mobile/modules/goat-thread-feed/tests/android/FeedCoreTest.kt`
  - `apps/mobile/modules/goat-pen/android/src/main/java/expo/modules/goatpen/BackgroundQuiesce.kt`
  - `apps/mobile/modules/goat-pen/android/src/test/java/expo/modules/goatpen/BackgroundQuiesceTest.kt`
  - `docs/design/devlog/2026-12-14-mobile-resume-freeze-android-native.md`
- **Out of scope (untouched):** all `ios/**` Swift files, `crates/**`, `apps/mobile/src/**`, `apps/web/**`.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `2a3a8a6916` (2026-12-14). Every Android module under `apps/mobile/modules/**/android/`
was read at this SHA.

### 1. `goat-thread-feed/android` (`FeedModel.kt`, `GoatThreadFeedView.kt`) — Findings (To Fix)
- **O(ops * rows) structural batch apply (`FeedModel.kt:226, 269-270, 319-321`):**
  - `FeedModel.Work` runs `rows.addAll(at, incoming); reindex()` on every `insert` op and
    `rows.removeAll { it.id in gone }; reindex()` on every `remove` op.
  - Observed baseline (`lidge` JVM, 3,000 held rows, 937-op catch-up batch matching PR #5958's `checkCatchUpBatch`:
    934 interleaved inserts after every 3rd row, 200 removals, 50 kind-changing reloads `status` -> `separator`):
    **32.32 ms median** (all 5 runs: `[31.79, 32.01, 32.32, 32.42, 43.39]` ms) purely in `FeedModel.apply`.
- **O(rows) eager copies and diff scan on every streaming token (`FeedModel.kt:226, 336-355`, `GoatThreadFeedView.kt:205, 233`):**
  - Unlike Swift's COW `Array`/`Dictionary`, Kotlin `FeedModel.apply` eagerly copies `rows.toMutableList()` and
    `HashMap(positions)` on every batch, and `Work.diff(old)` scans all `rows`, builds `oldIds: HashSet`, and
    allocates `FeedLane.values()` + two `laneKey()` strings per row even for a 1-op streaming `appendText`.
  - `GoatThreadFeedView.apply` (`:205`) allocates `before = model.rows.map { it.id }` and `update` (`:233`) allocates
    `oldPositions = before.withIndex().associate { ... }` even when `diff.removed` and `diff.reloaded` are empty.
  - Observed baseline (`lidge` JVM, 200 streaming `appendText` batches on a 3,000-row feed):
    **p50 = 0.3178 ms, p95 = 0.5612 ms** per token in `FeedModel.apply` alone.
- **O(rows^2) reset path (`GoatThreadFeedView.kt:219`):**
  - `before.filter { it !in after.toSet() }.forEach(::forget)` builds a fresh `Set` of `after` inside the `filter`
    predicate for every row in `before`.
  - Observed baseline (`lidge` JVM, 3,000 rows): **80.87 ms** just for `before.filter { it !in after.toSet() }`.
- **Adapter `stableIds` leak & kind-change reload hazard + uncoalesced notifications (`GoatThreadFeedView.kt:217-262, 361-362`):**
  - `forget(id)` never removes `id` from `stableIds`, leaking removed row IDs and reusing the old `stableId` across
    a `reloaded` row (which can change `FeedKind` / `itemViewType`, e.g., `status` -> `separator`).
  - `diff.reset` `DiffUtil.Callback.areItemsTheSame` compares only `id`, not `kind`, and never forgets rows whose
    `kind` changed across a reset.
  - Structural removals/insertions call `notifyItemRemoved` / `notifyItemInserted` one index at a time instead of
    coalescing contiguous runs into `notifyItemRangeRemoved` / `notifyItemRangeInserted`.
- **`shouldUseAndroidLayout` ratchet (`GoatThreadFeedView.kt:35`):**
  - `override val shouldUseAndroidLayout = true` is present and verified green (`android-expoview-missing-layout: 0/0`).

### 2. `goat-pen/android` (`BackgroundQuiesce.kt`, `NativeSuspension.kt`, `GoatPenModule.kt`, `PenLanDiscovery.kt`, `PenNetworkPath.kt`, `NativeFrameIngress.kt`)
- **Finding (To Fix): Main-thread lock contention in `BackgroundQuiesce.kt:23-41`:**
  - `GoatPenModule.kt:246-249` calls `backgroundQuiesce.foreground()` on the Android main thread inside
    `OnActivityEntersForeground`.
  - In `BackgroundQuiesce.kt:28-32`, the background mark lambda (running on `batchScheduler`) holds
    `synchronized(this)` **while invoking `emit(mark)`** (`emitAccountRoomEvent("onBackgroundQuiesce", ...)` ->
    Expo `sendEvent`).
  - If warm resume races with a firing 10 s or 30 s background quiesce mark, the Android main thread blocks on
    `@Synchronized fun foreground()` until `emit(mark)` returns.
  - Fix: evaluate `active && !destroyed && generation == current` under `synchronized(this)`, release the monitor,
    then call `emit(mark)`; similarly snapshot and clear `cancellations` under `synchronized(this)` in `foreground()`
    and `destroy()` before invoking cancellations outside the lock.
- **`NativeSuspension.kt:65-121` (Clean — no change):**
  - `ProcessLifecycleOwner` observer (`GoatPenModule.kt:121-129`) invokes `willEnterForeground`, `didBecomeActive`,
    `willResignActive`, `didEnterBackground` on main; `dispatch` only holds `lock` to flip `state` and copy
    `participants.toList()`, then submits participant callbacks to dedicated daemon thread `goat-native-suspension`.
  - `register` (`:65-76`) holds `lock` during initial catch-up by design (P12-15 invariant tested by
    `android-lifecycle.test.ts:106-108` and `NativeSuspensionTest.kt:73-79`); its sole participant is
    `GoatConversationCacheHost`, registered once per process on `goat-conversation-cache` before opening SQLite
    (0 open connections, 0 file I/O).
- **`GoatPenModule.kt`, `PenLanDiscovery.kt`, `PenNetworkPath.kt`, `NativeFrameIngress.kt` (Clean — no change):**
  - `OnCreate` runs entirely inside `lifecycleExecutor.execute { ... }`, adding `ProcessLifecycleOwner` observer via
    `mainHandler.post`.
  - `OnActivityEntersBackground` / `OnActivityEntersForeground` only call `backgroundQuiesce` and
    `lanDiscovery?.pause()`/`resume()` (which post to `goat-pen-lan` `ScheduledThreadPoolExecutor`; `nsd` and `prefs`
    are lazy and touched only on `goat-pen-lan`).
  - All resume-path Go calls (`evictPenTunnelSessions`, `updateAccountRoomNetworkState`, `networkPathSummary`,
    `localTailnet`, `forgetRelayWinners`, `subscribeAccountRoom`, `stopAccountRoom`, `accountRoomSnapshot`) run off
    Expo's shared queue on `ioExecutor` (enforced by `apps/mobile/modules/goat-pen/native-queue.test.ts`).
  - `NativeFrameIngress.route` copies the sink out of `lock` before calling `sink.ingest`.

### 3. `goat-pen-rs/android` (`GoatConversationCacheModule.kt`, `GoatConversationCacheHost.kt`, `GoatPenRsModule.kt`, `GoatClientCoreSockets.kt`, `GoatClientCoreBridge.kt`) — Clean
- `GoatConversationCacheModule` runs every `AsyncFunction` on its own `moduleScope` backed by single-thread
  `goat-conversation-cache` executor (never main, JS, or Expo shared queue). `OnDestroy` posts shutdown/unregister to
  `executor` without blocking.
- `GoatConversationCacheHost` lifecycle callbacks run on `NativeSuspension`'s thread; foreground transitions flip
  phase only and do not synchronously reopen SQLite/WAL on the main thread.
- `GoatPenRsModule` synchronous `Function`s take short mutex calls into `ClientCoreEngine` with no I/O;
  `GoatClientCoreBridge` drains on its own daemon thread `goat-client-core` and `detach` uses async `finish()`.

### 4. `goat-native-controls/android` & other Android modules — Clean
- `GoatNativeControlsModule.kt:34` (`OnActivityEntersForeground`) calls `secureWindow.onResumed(activity)` ->
  `SecureWindowFlag.kt:38-58`, which only schedules `decor.postOnAnimation` and a one-shot `OnDrawListener` when a
  clear was deferred across pause. Zero locks, zero I/O.
- `GoatMemoryPressureModule.kt`: `ComponentCallbacks2` drops `TRIM_MEMORY_UI_HIDDEN` and `< TRIM_MEMORY_RUNNING_LOW`,
  forwards higher levels via `sendEvent`. Zero locks, zero I/O.
- `GoatFoldPostureModule.kt`: `DefaultLifecycleObserver` `onStart`/`onStop` registers/unregisters the hinge sensor
  only when a vertical `FoldingFeature` is present.
- `GoatKeyboardCommandsModule.kt`, `GoatSecretInputModule.kt`, `GoatWorkspaceNavigationModule.kt`,
  `ConsumedClipboard.kt`, `goat-agent-notifications`, `goat-composer-editor`, `goat-highlights`, `goat-review-diff`,
  `goat-terminal`, `goat-widget-expiry`: no blocking warm-resume lifecycle hooks; `GoatSecretInputView`,
  `GoatWorkspaceNavigationView`, `GoatComposerEditorView`, and `GoatThreadFeedView` all declare
  `override val shouldUseAndroidLayout = true`.

## Implementation Plan (Updated after Dual A-Gate)
1. **`FeedModel.kt`:**
   - Add private `LinkedRows` backed by a single `HashMap<String, Node>` with doubly-linked
     `Node(var row: FeedRow, var prev: Node?, var next: Node?)` (eliminates 2 extra HashMaps and neighbor hash
     lookups), lazily initialized from `workingRows ?: baseRows` on the first non-empty `insert` or `remove` op
     (empty `insert` still validates `afterId` first); `finish()` materializes `ordered` and builds a fresh
     `workingPositions` map once in O(rows).
   - Keep `Work` allocation-free on read (`baseRows`, `basePositions`, never mutated in place so atomic rollback
     and `beforeRows = model.rows` are guaranteed), lazily cloning `ArrayList(baseRows)` only when a
     non-structural op mutates a row, and reusing `basePositions` untouched on non-structural batches.
   - `resetWindow` clears `linked = null`, assigns a fresh `workingRows = ArrayList(incoming)` and a fresh
     `workingPositions = buildPositions(incoming)` (never mutating `basePositions`); all `contains`/`row`/`setRow`
     helpers consult `linked`, else `workingPositions ?: basePositions` and `workingRows ?: baseRows`.
   - Track text updates as `TextKey(id, lane)` (no `:` splitting) and add an O(ops) non-structural fast path in
     `Work.diff`: `updated` sorted by ascending `positions[id]` (skipping sort when `size <= 1`), `text` filtered
     to exclude `id in updated` and sorted by ascending `(positions[id], lane.ordinal)` (`TEXT` before `OUTPUT`),
     100% matching baseline `Work.diff` and `reducer.ts`.
   - Keep `listInsertions(diff)` public (used by `FeedCoreTest.kt` and `GoatThreadFeedView.kt`).
2. **`GoatThreadFeedView.kt`:**
   - Capture `val beforeRows = model.rows` (O(1) reference, zero allocation) instead of `model.rows.map { it.id }`.
   - On `diff.reset`: build a single `afterById` `HashMap<String, FeedRow>(after.size)` in O(rows), count
     `keptSameKind`, call `forget(old.id)` for dropped rows and rows whose `kind` changed, clear both
     `markdownCaches.clear()` and `collapsedOverrides.clear()` (iOS parity, keeping `webViews` and `stableIds`
     for kept same-kind rows). When `keptSameKind == 0`, skip Myers `DiffUtil` and emit
     `notifyItemRangeRemoved(0, beforeRows.size)` + `notifyItemRangeInserted(0, after.size)` in O(1); otherwise
     run `DiffUtil.calculateDiff(..., false)` with `areItemsTheSame` checking both `id` and `kind`.
   - On non-reset: build pre-sized `oldPositions` ONLY when `diff.removed.isNotEmpty() || diff.reloaded.isNotEmpty()`;
     coalesce contiguous descending removal indices into `notifyItemRangeRemoved(start, count)` and contiguous
     ascending insertion indices into `notifyItemRangeInserted(start, count)`.
   - Remove `id` from `stableIds` inside `forget(id)` so removed rows do not leak and reloaded rows (including kind
     changes) always receive fresh stable IDs.
   - Preserve `override val shouldUseAndroidLayout = true` and `contract.test.ts` invariants (never
     `notifyDataSetChanged` or `submitList`).
3. **`BackgroundQuiesce.kt`:**
   - Keep `@Synchronized` on `background()` across `schedule(...)` (prevents racing `OnDestroy`'s
     `batchScheduler.shutdown()`).
   - Remove `@Synchronized` from both `foreground()` and `destroy()`, using a private helper to snapshot/clear
     `cancellations` under `synchronized(this)` and invoke cancellations outside the monitor.
   - Release `synchronized(this)` before invoking `emit(mark)` so `OnActivityEntersForeground` on the Android main
     thread never blocks on an in-flight mark callback.
4. **Tests (RED -> GREEN):**
   - `FeedCoreTest.kt`: add 3,000-row catch-up batch (937 ops) ordering + timing check, 200-op streaming
     `appendText` timing on 3,000 rows, moved-reload ordering, out-of-order multi-row non-structural `appendText` +
     `updateItem` + combined `updateItem`/`appendText` suppression + colon-ID tests, and mixed-op (`appendText` ->
     `insert`/`remove`, `insert` -> `resetWindow` -> `appendText` -> `insert`) + atomic rejection rollback tests.
   - `GoatThreadFeedViewTest.kt` (Robolectric): add 3,000-row catch-up batch test (verifying adapter count, exact
     order, kind-change `SEPARATOR` holder replacement on a laid-out row, and elapsed ms), moved-reload &
     swapped-reloads ordering tests (`[u1, st1, a1]` -> `[a1, u1, st1]`, `[a, b, c]` -> `[c, b, a]`, `[a, b]` ->
     `[b, a]`), and 3,000-row `resetWindow` tests covering both cross-class kind swap (`ASSISTANT` `MarkdownHolder`
     -> `SEPARATOR` `CardHolder` on a visible row with `newHolder !== oldHolder` and fresh `stableId`), same-kind
     `stableId` preservation, and disjoint 3,000-row reset timing.
   - `BackgroundQuiesceTest.kt`: add concurrency regression test with bounded `await` + `finally` latch release
     proving `foreground()` returns immediately while `emit(mark)` is blocked on another thread (RED on baseline,
     GREEN after fix).

## Dual A-Gate Summary (2026-12-14, 2x `antigravity / gemini-4-neon`)
- **Reviewer 1 (`thr_7ae34b60e4f1b29e6170f5704b56ea87`, Feed Model & RecyclerView):** `REQUEST_CHANGES` -> 3 P1s
  (non-structural `Work.diff` ordering/suppression/colon-ID spec, mixed-op `workingRows`/`workingPositions`/`LinkedRows`
  state-machine invariants, and Robolectric kind-change `ViewHolder` identity test rigor) + 1 P2 (disjoint
  `diff.reset` O(1) fast path + `collapsedOverrides.clear()` iOS parity) + P3s (single-map `Node` `LinkedRows`,
  empty-op guard, streaming timing proof). All P1/P2/P3 items incorporated above.
- **Reviewer 2 (`thr_7ad74b60e4e5f819616cf5704b5301b0`, Android Lifecycle & Locking):** `APPROVE` (0 P0/P1). Confirmed
  complete Android module audit and `BackgroundQuiesce.kt` fix safety; P2/P3 guardrails (remove `@Synchronized` on
  both `foreground()` and `destroy()`, keep `@Synchronized` on `background()`, bounded `await` + `finally` release
  in concurrency test) incorporated above.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/ab7c82ab` | ResumeFreeze-L1-Android | Android native feed + warm-resume parity | `c4b845a82d` + C-Gate P3 polish (2026-12-14) |

## Verification Proofs (RED -> GREEN, Observed on `lidge`)

### RED (Baseline `2a3a8a6916` + new regression tests before production fixes)
- `BackgroundQuiesceTest` (`K2JVMCompiler` 2.3.0 + JUnit 4.13.2): **2/3 FAILED** (`foregroundDoesNotBlockWhileEmitIsInFlight`,
  `destroyDoesNotBlockWhileEmitIsInFlight` both blocked >1 s on `@Synchronized` while `emit(mark)` was in flight).
- `GoatThreadFeedViewTest` (Gradle + Robolectric SDK 35, `:goat-mobile-thread-feed-native:testDebugUnitTest`): **3 FAILED**
  - `catchUpBatch3000RowsMaintainsOrderAndReplacesReloadedViewHolder`: **99.14 ms** (run 2: **98.14 ms**), FAILED on stale `stableId` across kind-changing reload.
  - `movedReloadAndSwappedReloadsOrderCorrectlyWithFreshStableIds`: FAILED on stale `stableId` across moved reload.
  - `resetWindowReplacesKindChangedHolderAndPreservesSameKindStableId`: FAILED on stale `stableId` / non-replaced holder on `ASSISTANT` -> `SEPARATOR` reset.
  - `disjointResetWindow3000RowsReplacesAllRowsCleanly`: **193.80 ms** (run 2: **225.61 ms**).
- `FeedCoreTest` (`K2JVMCompiler` 2.3.0):
  - `FeedModel catch-up (3000 held, 937 ops)`: **53.78 ms** cold; warmed-up 5-run median **32.32 ms** (`[31.79, 32.01, 32.32, 32.42, 43.39]` ms).
  - `FeedModel streaming append (3000 rows, 200 ops)`: **p50 = 0.3180 ms, p95 = 0.6010 ms**.
  - Baseline `before.filter { it !in after.toSet() }` (3,000 rows): **80.87 ms**.

### GREEN (After production fixes on `lidge`)
- `FeedCoreTest` (`K2JVMCompiler` 2.3.0): **1551/1551 checks passed**
  - `FeedModel catch-up (3000 held, 937 ops)`: **3.24 ms** cold (**16.6x faster**); warmed-up 5-run median **1.65 ms**
    (`[1.29, 1.50, 1.65, 2.04, 2.08]` ms, **19.6x faster**).
  - `FeedModel streaming append (3000 rows, 200 ops)`: **p50 = 0.0053 ms, p95 = 0.0089 ms** (**60x–67x faster**; warmed-up `p50 = 0.0060 ms, p95 = 0.0105 ms`).
- Gradle + Robolectric (`./gradlew --no-daemon -Pandroid.builder.sdkDownload=false :goat-mobile-thread-feed-native:testDebugUnitTest :goat-native-controls:testDebugUnitTest`): **BUILD SUCCESSFUL**
  - `GoatThreadFeedViewTest`: **9/9 tests passed** (0 failures, 0 skipped)
    - `catchUpBatch3000RowsMaintainsOrderAndReplacesReloadedViewHolder`: **53.48 ms** (down from **98.14–99.14 ms**; model + Robolectric RecyclerView layout pass), verified `SEPARATOR` `ViewHolder` replacement & fresh `stableId`.
    - `disjointResetWindow3000RowsReplacesAllRowsCleanly`: **44.82 ms** (down from **193.80–225.61 ms**, **4.3x–5.0x faster**).
    - `movedReloadAndSwappedReloadsOrderCorrectlyWithFreshStableIds` & `resetWindowReplacesKindChangedHolderAndPreservesSameKindStableId`: PASS.
  - `goat-native-controls` (`GoatFoldPostureTest` 4, `GoatKeyboardCommandsDispatcherTest` 2, `SecureWindowFlagTest` 5): **11/11 tests passed**.
- `goat-pen` Kotlin JUnit suite (`BackgroundQuiesceTest`, `InboundBatcherTest`, `LanDiscoveryCoreTest`, `NativeFrameIngressTest`, `NativeSuspensionTest`): **31/31 tests passed** (0.029 s).
- Mobile module contract & freezeGuard tests (`pnpm --filter @goat/mobile test modules/ src/freezeGuard.test.ts`): **16 files, 105 passed** (1 skipped in unrelated `goat-pen-rs/linking.test.ts`, 0 failures).
- `pnpm --filter @goat/mobile typecheck`: **PASS** (exit 0).
- `pnpm check:ratchets`: **PASS** (exit 0; `android-expoview-missing-layout: 0/0`).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: **PASS** (`discipline: 0 finding(s)`).
- `NOT RUN`: on-device Android emulator/hardware warm-resume trace (lidge headless Linux; verified via Robolectric SDK 35 + JVM Kotlin/JUnit).
- `NOT RUN`: `goat-pen-rs` Android Kotlin compile (left unlinked with `GOAT_MOBILE_LINK_PEN_RS=0`; no `goat-pen-rs` files were modified).

## Dual C-Gate Summary (2026-12-14, 2x `antigravity / gemini-4-neon` on `c4b845a82d`)
- **Reviewer 1 (`thr_1066ec6288930410cd8f8987e5ebf159`, FeedModel & RecyclerView):** `APPROVE` (0 P0, 0 P1, 0 P2).
  Independently verified `FeedCoreTest` (1551/1551) and `contract.test.ts` (22/22). P3s taken: assert `a1` fresh
  `stableId` on step 2 crossed swap in `GoatThreadFeedViewTest.kt` and update devlog check status/SHA.
- **Reviewer 2 (`thr_106aec628896ece7cd998987e5f445de`, Concurrency, Scope & Contracts):** `APPROVE` (0 P0, 0 P1, 0 P2).
  Independently verified `check-discipline.ts` (`0 findings`), `modules/` + `freezeGuard.test.ts` (16/16 files),
  and `android-expoview-missing-layout` ratchet (`0 findings`). P3s taken: move `fgThread.join`/`destroyThread.join`
  into `finally` in `BackgroundQuiesceTest.kt` and update devlog check status/SHA.

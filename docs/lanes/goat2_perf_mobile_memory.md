# goat2_perf_mobile_memory (PERF-P1-06)

Row: docs/backlog/P1.md "Performance" PERF-P1-06: phone per-row cache upserts, real eviction on memory warnings,
iPad split-view batching. Branch `goat2_perf_mobile_memory`, host cursor (4-core Linux VM). Tests ran with the
pinned Node 26.12.1 (the GOAT host's bundled runtime on PATH; this VM's nvm has only Node 22).

Coordination: goat2_perf_mobile_fleet (cc-06, thr_1394754f67f74760b6751984af91c3be) owns HomeRouteScreen.tsx,
HomeScreen.tsx, shellMethod.ts, fleetInterest.ts, session.ts and the runtime.ts shell baseline. This lane edits none
of them; it hands the split-view numbers over (agreed 2026-12-04).

GOAT 1 (916b5ccc1b2): the same single-row `saveShell` (apps/mobile/src/connection/environment-cache-store.ts:141)
and the same iOS-only worklet GC hook (apps/mobile/src/lib/useUiRuntimeMemoryWarningGc.ts:12), no Android
memory hook. Nothing to lift: all three fixes are new code.

## Verdicts

| Part | Verdict | Before (origin/goat2) | After |
|---|---|---|---|
| Per-row shell cache | FIXED | 219,178 bytes and 2.4 ms per saveShell with 3 of 150 rows changed (the whole snapshot as one row) | 4,381 bytes and 0.48 ms per update; reload in a new process stays incremental |
| Memory warning eviction | FIXED | iOS: only the worklet runtime GC, 0 bytes of JS heap released; Android: no signal at all (RN emits `memoryWarning` on iOS only) | 24 cached thread histories (600 lines each): 21.1 MB retained -> 3.9 MB after a warning (open thread kept); expo-image memory cache and video thumbnails cleared; Android `onTrimMemory` forwarded by GoatMemoryPressure |
| iPad split-view batching | MEASURED, handed to goat2_perf_mobile_fleet (owner of HomeRouteScreen) | 3 of 25 machines streaming: 12 shell batches/s -> 12 Home renders/s in split view; each batch notifies the list atom 6 times = 72 list recomputes/s (0.48 ms each on x86) | fleet lane's coalescing; guard test: <= 1 Home render per batch |

Measurements: 25 machines x 6 threads = 150 rows. Shell cache on real SQLite (`node:sqlite` behind
`MobileDatabase.make`), bytes are what crosses into SQLite per save, median of 20 updates. Heap: `heapUsed` after
two forced GCs in the client-runtime test. Numbers are from an x86 VM; a phone is several times slower per byte and
per recompute, so the ratios are what transfers.

## What changed

- `apps/mobile/src/persistence/mobile-database.ts`: table `shell_cache_rows` (outside the LRU pruner, so a shell
  is never half evicted), optional `loadShellRows` / `saveShellRows` (one transaction), clears and
  `inspectCaches` cover it (one record per environment).
- `apps/mobile/src/connection/shell-cache-rows.ts`: plans a save as head + projects + order + one row per thread;
  rows unchanged by reference skip encoding, rows whose content digest is unchanged skip the write.
- `apps/mobile/src/connection/environment-cache-store.ts`: `saveShell` / `loadShell` use the rows; an old
  single-row snapshot still loads and is replaced on the next save; a partial or corrupt row set is a miss and is
  dropped; a failed write makes the next save rewrite every row. Databases without the new methods keep the old path.
- `packages/v1/client-runtime/src/goat2/threadMethod.ts`: `trimDefaultGoat2ThreadCursorStore()` keeps only threads
  with a live subscription (refcounted); exported through `@goat/client-runtime/connection`.
- `apps/mobile/src/lib/memoryWarningEviction.ts`, `useUiRuntimeMemoryWarningGc.ts`,
  `src/native/AndroidMemoryPressure.ts`, Kotlin `GoatMemoryPressureModule` (goat-native-controls): iOS
  `memoryWarning` and Android trim levels >= RUNNING_LOW except UI_HIDDEN (plus `onLowMemory`) run the eviction.
- `apps/mobile/src/state/splitViewRenders.measure.test.ts`: split-view harness for the fleet lane.

Not evicted, on purpose: cached shells of sleeping peers (`loadedCachedShellSnapshots`, apps/mobile/src/state/threads.ts)
are the rows Home shows for machines 4..25; the GOAT 2 shell cursor entries (shellMethod.ts, fleet lane's file) are the
in-memory resume PERF-P0-08 relies on and are small (cards only).

## Tests

- `apps/mobile/src/connection/environment-cache-store.rows.test.ts` (7, red first: 219,178 > 21,920 bytes)
- `packages/v1/client-runtime/src/goat2/threadMethod.memoryWarning.test.ts` (red first: no eviction existed)
- `apps/mobile/src/lib/useUiRuntimeMemoryWarningGc.test.ts` (iOS event and Android listener both evict)


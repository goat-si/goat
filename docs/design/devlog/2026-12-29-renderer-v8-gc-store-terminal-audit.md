# 2026-12-29 — Renderer V8 GC, Store/Cache Bounds, Terminal & Client-Transport Audit

- **Base**: `origin/goat2` (`d3a821103c17ffdd03059c1f3cab91d1432fbe56`)
- **Implementation commits**: `32a8aa77eab6cad61ea825a685c6ea55cefdc9ee` (Phase B fixes + regression tests), `9c1516139e4282e82590802703b167ce10f9ffd1` (C-Gate Round 1 P1/P3 fixes + regression tests)
- **Exclusive write scope**: `apps/web/src/state/`, `apps/web/src/providers/`, `apps/web/src/terminal/`, `packages/goat2-client/src/` (excluding `hostClient/feeds.ts` fleet-summary wiring), `docs/design/devlog/`. `crates/goat2-host-core/src` `+0L`.

## Context & Problem Statement

- **Reported**: Live profiling of the nightly desktop Renderer showed 47% of Renderer CPU spent in V8 GC, with a prior session reaching 2.96 GiB RSS (1.58 GiB V8 heap).
- **Goal**: Eliminate real hot-path allocation churn ("clone-the-world" reducers/selectors), 60Hz broad `client.subscribe` fan-out storms, terminal output string-copy/emit storms, and unbounded in-memory caches/maps across the client transport, state stores, providers, and terminal runtime.

## Audit Summary (Phase P + Phase A)

### Verified Non-Issues Rejected in Phase A
- `Atom.family` in `effect@4.1.3` (`effect/dist/reactivity/Atom.js`) already uses `WeakRef` + `FinalizationRegistry` with `keepAlive: false` by default (`appAtomRegistry`); unmounted family atoms are collected automatically.
- `HostClientSnapshot.writeCard` (`packages/goat2-client/src/hostClient/snapshot.ts`) intentionally copies `cards` on the first write of each 150ms `cardDraft` batch so `cardRevisions` (`WeakMap`) and incremental card indexes remain immutable.
- `GlyphAtlas` (`apps/web/src/terminal/ghostty/webglAtlas.ts`, bounded by `ATLAS_SIZE = 2048`), `PlainCells` (`MAX_PAIRS = 32`), `ControlFrameBuffer` (128 frames / 128 KiB), `Outbox` confirmation tracker (128 threads x 512 ids), and `pullRequests.ts` caches (already bounded via `trimOldest` + `registerIdleReclaimer`) were verified already bounded.
- Zero `URL.createObjectURL` calls exist within the four audited source trees.

### Confirmed High-Impact Culprits Fixed in Phase B

#### 1. Clone-the-World Allocation Churn
- `packages/goat2-client/src/queueFold.ts` (`applyQueueFoldLine`): Previously cloned 6+ queue arrays and `heldInputs.map(...)` on every `LogLine` (including `item.completed` and non-queue lines, >95% of log volume). Added fast paths (guarded by `needsFoldNormalization`) that return `fold` unchanged on non-queue lines and preserve all queue array references on `item.completed` and `run.accepted`.
- `packages/goat2-client/src/deriveThread.ts`: Guarded the per-line `openRequests` scan and `pendingIds(before)` / `pendingIds(after)` `Set` + array allocations so they skip whenever queue array references are unchanged or empty.
- `packages/goat2-client/src/threadSync.ts` (`mergeLines`): Added an O(N) two-pointer merge fast path for strictly-ascending `seq` inputs (zero `Map`, zero `.sort()`), falling back to `Map` + `.sort()` when unsorted or containing internal duplicates.
- `packages/goat2-client/src/hostClient/snapshot.ts`, `state.ts`, `core.ts`: Tracked `threadChunksSyncedRef` (seeded on cache hydration in `core.ts`) so `notify()` skips duplicate full-map `syncThreadChunks` diffing after `flushStreamDrafts()` already applied `changedThreads`. Added `invokeListeners()` + single-entry extraction so single-listener hot paths avoid `[...set]` / `[...map]` allocations while preserving full re-entrancy safety.
- `packages/goat2-client/src/terminalOsc.ts` (`createOscScanner`): Replaced char-by-char scanning and 1-char array pushes with `indexOf` fast-skip in `ground` mode and run slicing in `osc` mode.
- `packages/goat2-client/src/zstdDecode.ts`: Inlined short literal and dictionary copies (`<= 16` bytes) in the inner sequence loop to avoid per-sequence `Uint8Array.subarray()` allocations.
- `apps/web/src/state/turnThreadCardPlace.ts`: Replaced per-tick `JSON.stringify` + `JSON.parse` snapshot encoding with a reference-stable `useRef` cache (`lookupEqual`), cached card machines per `cards` reference in a `WeakMap`, cached `knownMachinesOfFleet` in a `WeakMap`, and eliminated array allocations in `findMachineByName`.
- `apps/web/src/state/entities.ts`: Added an O(1) `card.parent === null` fast path in `rootIdOf` (skipping `new Set()`), and an O(1) `card === prev.card` fast path in `useQuietThreadShell` skipping 45-field `QuietCardKey` allocation when unrelated cards update.
- `apps/web/src/terminal/ghostty/core.ts`, `outputPacer.ts`, `plainCells.ts`: Cached `GhosttyStyle` field addresses once in `initialize()` (eliminating per-dirty-row layout lookups, closures, and tuple arrays in `readRow()`), reused `EMPTY_DIRTY_ROWS` when `dirty === 0`, reused `EMPTY_CHUNK` in `OutputPacer`, and added a bounded 256-entry frozen color cache to `colorOf(rgb)`.

#### 2. 60Hz Broad `client.subscribe` Fan-Out Storms
- `apps/web/src/providers/accountView.ts`: Switched from `client.subscribe` (which ran `JSON.stringify` on every 60Hz streaming frame) to `client.watchHostStatus` (with `subscribe` fallback for minimal test doubles) and replaced `JSON.stringify` with structural `accountViewEqual`.
- `apps/web/src/providers/providerOrder.ts`: Switched `multiAccountSettings` subscription to `hostStatusSubscriber(client)` (with fallback) and connection-open tracking to `client.subscribeConnection ?? client.subscribe`.
- Switched 5 connection-only `client.subscribe` sites to `subscribeConnection` (with `subscribe` fallback): `apps/web/src/state/threadTerminals.ts`, `apps/web/src/state/review.ts`, `apps/web/src/state/vcsOps.ts`, `apps/web/src/state/queries.ts`, `apps/web/src/state/checkpointRollback.ts`.
- Switched 5 cards-only `client.subscribe` sites to `cardsSubscribeOf(client)`: `apps/web/src/state/entities.ts` (`useProjects`, `useThreadShells`), `apps/web/src/state/environments.ts`, `apps/web/src/state/device.ts`, `apps/web/src/state/checkpointPlanRestore.ts`.

#### 3. Terminal Output Churn & Unbounded Caches / Maps
- `apps/web/src/terminal/terminalRuntime.ts`: Replaced per-chunk 32 KiB `(tail + data).slice(-32768)` string copying with a bounded chunk ring buffer materialized lazily in `tail()` and `tailSuffix()` (last 1024 chars for quiet prompt checks); coalesced `lastActivityAt`-only store emits to at most once per `TERMINAL_ACTIVITY_EMIT_INTERVAL_MS` (1000 ms) while keeping exact `lastOutputAt` for `NEEDS_YOU_QUIET_MS`; added `MAX_TERMINAL_RUNTIME_ENTRIES = 128` LRU cap (evicting before insert, preferring exited entries, clearing `quietTimer`); registered `registerIdleReclaimer` to drop idle/exited tails (and all tails under `memory-watchdog`).
- Bounded remaining unbounded caches with LRU eviction / settlement cleanup:
  - `packages/goat2-client/src/hostClient/commands.ts` & `connection.ts`: `terminalScopes` capped at `MAX_TERMINAL_SCOPES = 512`, cleared on `onRefusal`.
  - `packages/goat2-client/src/feedCommands.ts`: `startThreadOnce` `uncertain` capped at `MAX_UNCERTAIN_STARTS = 64`; `trackedMutationOnce` uncertain entries capped at `MAX_UNCERTAIN_MUTATIONS = 128` without ever evicting active `pending !== null` entries.
  - `packages/goat2-client/src/frameRouter.ts`: `lastAgentCursors` capped at `MAX_AGENT_CURSORS = 64`.
  - `apps/web/src/state/threadTerminals.ts`: idle `ThreadTerminals` registries capped at `MAX_IDLE_THREAD_TERMINAL_REGISTRIES = 64` + `registerIdleReclaimer` cleanup (tracked via `WeakRef` to preserve `HostClient` GC).
  - `apps/web/src/state/device.ts`: `detailLanes` entries deleted in `.finally()` once settled.
  - `apps/web/src/state/sourceControl.ts`: `requests` capped at `MAX_CLONE_REQUESTS = 64`.
  - `apps/web/src/state/checkpointRollback.ts`: `revertingByThread` and `undoByThread` bounded via `withNewestThread` (`MAX_CHECKPOINT_THREADS`).
  - `apps/web/src/providers/providerSignInReconcile.ts`: expired entries pruned past `RECENT_MS` + capped at `MAX_RECONCILE_ENTRIES = 128`.
  - `apps/web/src/providers/hostProviderPort.ts`: `pendingSetupKeys` capped at `MAX_PENDING_SETUP_KEYS = 128`.
  - `apps/web/src/terminal/terminalSurfaces.ts`: `focusedAt` capped at `MAX_FOCUSED_AT_ENTRIES = 256` (evicting unmounted surfaces first).
  - `apps/web/src/terminal/projectScriptRun.ts`: `runErrors` capped at `MAX_RUN_ERRORS = 64`.

## Independent Code C-Gate Review

- **Round 1** (on `32a8aa77ea`, `REQUEST_CHANGES`): Caught 3 real P1 issues and 3 P3 nits:
  1. `[P1]` `terminalRuntime.ts`: `evictIfNeeded()` ran after inserting a new `"starting"` entry and could self-evict when all 128 existing slots were `"running"`. Fixed by evicting before insert (`evictOneBeforeInsert()`) + regression test.
  2. `[P1]` `hostClient/core.ts` & `snapshot.ts`: `threadChunksSyncedRef` was uninitialized after cache hydration, which would skip deletion diffing if a hydrated thread was removed on the first state mutation. Fixed by seeding `this.threadChunksSyncedRef = state.threads` in `core.ts` and falling back to `before` in `syncThreadChunks` + regression test.
  3. `[P1]` `hostClient/snapshot.ts`: Direct live `Map`/`Set` iteration when `size === 1` broke re-entrancy safety if a sole callback unsubscribed + re-subscribed itself or added a sibling. Fixed via `.values().next().value` / `.entries().next().value` extraction before invocation (`invokeListeners`) + regression test.
  4. `[P3]` Added `hasOwnProperty` guard in `accountView.ts` `stringRecordEqual`, added `this.kept.size === 0` to `ThreadTerminals.isIdle()`, and removed dead hardcoded subId emits in `rendererGcBounds.test.tsx`.
- **Round 2** (on `9c1516139e`, **APPROVE**): All 3 P1s and 3 P3s verified resolved with 0 regressions.

## Verification (Observed on Final HEAD)

- Targeted client Vitest suites (`packages/goat2-client`): 11 files, 163/163 tests passed (including `src/perfBounds.test.ts` 7/7).
- Targeted web Vitest suites (`apps/web`): 24 files, 187/187 tests passed (including `src/state/rendererGcBounds.test.tsx` 5/5).
- Typecheck: `pnpm --filter @goat2/client typecheck` and `pnpm --filter @goat2/web typecheck` exited 0.
- Discipline check: `node scripts/check-discipline.ts origin/goat2 HEAD` -> `0 finding(s)`.
- Surface & client parity: `pnpm check:parity` -> `surface parity: 0 finding(s)`, `client parity pairs: 0 finding(s)`.
- `crates/goat2-host-core/src`: `+0L` (untouched).
- `NOT RUN:`: Live desktop/Chromium visual screenshot capture (`ui-screenshot-waived`: non-visual V8 GC, cache eviction, reducer structural-sharing, and subscription fan-out fixes with zero UI/layout/visual changes).
- `NOT RUN:`: Rust `cargo test` (zero Rust files touched; pure TypeScript/JS lane).

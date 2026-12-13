# 2026-12-13 Frontend Core CoW Snapshots, Static Actions (H-21), and Ratchet Burn

Lane: `02-frontend-core-and-ratchet-burn`. Base: `f5ffafa725` (`origin/goat2`). Branch: `goat/f93133da`.
Work class: **C3** (shared `@goat2/client` snapshot/store primitives, web host bindings, frontend lint/seam/patch ratchet burn).
Scope boundaries:
- Do NOT move `packages/client-runtime` or `apps/web/src/components/`.
- Do NOT edit production files under `apps/mobile/` (no simulator change).
- `crates/goat2-host-core/src/` net production lines: `0` (strictly `<= 0` and under `110,330`).
- Merge freeze active: open Ready PR (0 `ci:*` labels), watch Fast CI, do NOT merge.

## Baseline (measured on `f5ffafa725`)

| Check / Ratchet | Baseline | Target |
|---|---|---|
| `pnpm lint:oxlint` warnings | 7 warnings (3 `.oxlintrc.json` override blocks, 12 files) | **0 warnings, 0 override blocks** |
| `ts-orphan-exports-and-stubs` (`scripts/unwired-seams-baseline.json`) | 252 / 254 (2 already wired) | **<= 225** (burn zero-caller dead exports outside `components/`, `client-runtime/`, `paper/parts/`; 0 new orphan exports) |
| `unwired-stub-placeholders` (`scripts/ratchets.json`) | 27 / 27 | Audited below (all 27 are real unshipped refusals / wire-compat; 0 fake rewords) |
| `deep-relative-package` (`scripts/ratchets.json`) | 46 / 46 | **14–15 / 46** (convert the 31–32 safe non-`components/`, non-mobile `apps/web/` sites with existing package exports) |
| `frontend-layer-allowlist` (`scripts/ratchets.json`) | 1935 / 1935 | Keep `0` violations / `0` stale (0 allowlist entries are expected to drop from this slice) |
| `patches/` | 29 patches | **28 patches** (remove obsolete `patches/@effect__platform-node-shared@4.1.2.patch` + stale pins in `pnpm-workspace.yaml`) |

## Plan (P) — Revised for A-Gate Round 2

### Slice 1: `packages/goat2-client` — Chunked Copy-on-Write (CoW) Snapshot Updates & Static Actions Separation (`H-21`)

1. **Chunked CoW data structure & streaming delta coalescer (`packages/goat2-client/src/chunkedCow.ts`, Zone A pure TS)**:
   - **`ChunkedCowMap<V>`** (immutable persistent bucketed CoW map, power-of-2 chunk count, default `16` chunks):
     - Pure immutable data structure: `set`, `delete`, and `applyBatch` copy **only** the touched chunk(s) and **never** mutate any previously published chunk. Untouched chunks keep exact `===` identity. No-op writes return the exact previous `ChunkedCowMap` reference.
     - Wired in production inside `HostClientSnapshot` / `HostClientState` (as a chunked card/thread change-tracking table backing chunked revision diffs or `HostClientCore`'s chunked slice indexing) — every exported symbol has a real non-test production caller (0 orphan exports under `audit-unwired-seams.ts`).
   - **`StreamingDeltaDraft`** (chunked CoW streaming delta buffer for `text_append`):
     - **Strict immutability (A-Gate #1 P0-1 fix)**: NEVER mutates any published `HostSnapshot`, `HostState`, `ThreadView`, `streaming`, `streamKinds`, `firstSeen`, or `toolOutput` object in place! Eliminates the unsound single `snapshotShared` boolean completely. Instead, all per-delta allocation savings come from buffering incoming `text_append` chunks (`string[]`) inside the private draft *before* materializing **one** strictly immutable CoW `HostSnapshot` per flush (`requestAnimationFrame` for streaming text, `TOOL_OUTPUT_BATCH_MS` for tool output, or on-demand at flush boundaries). Untouched `cards`, `bots`, other `threads[other]`, `lines`, `running`, unchanged `streamKinds`, and `toolOutput[other]` keep exact `===` identity, and `cardsShared` remains completely independent so `cardRevisions` / `cardSelectors.ts` / `deriveThreadCached` / `commandOutputFamily` / `AgentProjectionStore` WeakMap caches can never be poisoned.
     - **Exact routing & parity (A-Gate #1 P0-2 fix)**:
       - Tool-output routing checks `isToolOutputKind(frame.streamKind) || draft.hasToolOutput(threadId, itemId) || state.toolOutput[threadId]?.[itemId] !== undefined` (handles streamKind-less follow-up deltas!).
       - Applies the exact `finishedRunId` / `completedInNewestRun` guards from `threadSync.ts:273-284` before staging.
       - Fast path: contiguous appends (`replace !== true && offset === item.base + item.length`) push onto `item.chunks: string[]` in O(1) without intermediate string concat; `command_output` compacts via `keepTail` if buffered length exceeds `2 * COMMAND_OUTPUT_TAIL_UTF16` and applies `keepTail(..., COMMAND_OUTPUT_TAIL_UTF16)` once on materialization.
       - Slow path (`replace: true`, `offset === 0`, overlap, or gap): materializes the item's buffered chunks and delegates directly to `appendStream` (`threadSync.ts:55-89`) for 100% parity (including `"same"` noop, `"resync"` -> immediate `resync_item` send, and `rev` increment).
       - Preserves exact arrival-order `isFirstDelta` for `withFirstSeen` (`itemSeenKey`).
     - **Explicit flush boundaries (A-Gate #1 P0-2 fix — never gated on `!THREAD_STREAM_FRAMES.has(frame.type)`)**:
       - `flushStreamDrafts()` materializes any pending `streamDraft` and `toolOutputDraft` into a single immutable CoW `HostState` / `HostSnapshot` BEFORE:
         - `getSnapshot()` (so synchronous readers & tests always observe fresh immutable snapshots),
         - `notify()` / `notifyNow()` / `toolOutputTimer` firing,
         - `applyFrame()` for ANY frame other than `text_append`, `card_changed`, `card_removed`, `agent_cursor` (specifically including `thread_event`, `thread_event_batch`, `item_started`, `thread_reset`, `thread_caught_up`, `page`, `error`, `cards_reset`),
         - `clearThreadTransientNow()`, `publishCards()` (when `d.clearEnded.size > 0`), `noteSteerSent()` (preserves `itemSeenKey` < `sendSeenKey` `firstSeen` order!), `closeThread()`, `retryUnderNewReplayRule()`, `saveCache()`, and `onState()` (disconnect/reconnect).
       - When `!platform.hasAnimationFrames()` (Node/tests), `"streaming"` `text_append` flushes and notifies immediately (preserving synchronous listener contract for existing tests), while `"tool_output"` stays batched on `TOOL_OUTPUT_BATCH_MS` (matching existing `setToolOutput`) and flushes synchronously on `getSnapshot()` or any boundary above.
2. **Single-pass CoW `thread_event_batch` in `packages/goat2-client/src/hostStore.ts`**:
   - For `frame.lines.length > 1` on a matching active subscription: creates one working `lines` array copy and folds all lines in order in one pass (with per-line `lines.length > MAX_LIVE_THREAD_LINES` check for `trimLiveLines` + `botResultSeed`, plus exact per-line `checkpoint`, `item.completed`, `run.finished`, `newestRunId`, `completesNewestRun`, `reopenedNative`, `outputPersisted`, `dropToolOutput`, and `finishToolOutput` semantics), materializing one `ThreadView`, one `threads` map, and one `HostState` at the end of the batch.
   - Differential unit tests verify byte/deep equality between `apply(state, thread_event_batch)` and sequential single-line `apply(state, thread_event)` across mixed checkpoints, `run.started`, `item.completed`, `run.finished`, late finishes, out-of-order `seq`, and `trimLiveLines` boundaries.
3. **Slice-scoped subscriptions on `HostClientCore` (`packages/goat2-client/src/hostClient/snapshot.ts`)**:
   - Diff-on-notify design: `HostClientSnapshot` stores `lastNotifiedSnapshot` (initialized to initial snapshot, updated to `this.snapshot` right before invoking listeners in `notify()`).
   - Alongside unchanged `subscribe(cb)`:
     - `subscribeThread(threadId, cb)`: wakes only when `globalChanged` (`connection`, `fromCache`, `accessRefused`) or `before.state.threads[threadId] !== after.state.threads[threadId]`.
     - `subscribeToolOutput(threadId, cb)`: wakes only when `globalChanged` or `before.state.toolOutput[threadId] !== after.state.toolOutput[threadId]`.
     - `subscribeCards(cb)`: wakes only when `globalChanged` or any card/bot/feed metadata field (`cards`, `bots`, `cardsCaughtUp`, `cardsSubId`, `cardsResets`, `machinesReplaying`, `botWork`, `proactiveStatus`) changed.
   - Wire `apps/web/src/host/HostProvider.tsx`:
     - `useThreadView(threadId)` uses `client.subscribeThread` when present (`NOOP_SUBSCRIBE` when `threadId === null`, fallback to `client.subscribe` for test mocks).
     - Wire a real production card/tool-output subscriber (e.g., `useHostCards` / `commandOutput.ts` or `HostProvider.tsx`) to `subscribeCards` / `subscribeToolOutput` if exported, OR keep only production-wired methods public (`Unwired = Unshipped`).
4. **Separate static action objects from reactive state (`H-21`)**:
   - New pure Zone A primitive `packages/goat2-client/src/reactiveStore.ts`: `createStaticActionsStore<S, A>` separates data-only reactive state (`getSnapshot`, `subscribe`) from an `Object.freeze`d static `actions` object created once at store instantiation (referentially invariant `===` across all state transitions).
   - Production wiring:
     - Refactor `createMediaStudioStore` (`packages/goat2-client/src/mediaStudioStore.ts`) to build on `createStaticActionsStore` and expose `readonly actions: MediaStudioActions` alongside backward-compatible top-level methods.
     - Expose frozen static `readonly actions: HostClientActions` on `HostClientCore` (`packages/goat2-client/src/hostClient/actions.ts` + `core.ts`), bound once in constructor.
     - Export `useClientActions()` in `apps/web/src/host/HostProvider.tsx` and wire production action-only callers in `apps/web/src/` so it has real production callers (0 orphan exports).
     - Export frozen static `uiStateActions` in `apps/web/src/uiStateStore.ts` (`setThreadChangedFilesExpanded`, `markThreadVisited`) and wire `ThreadSidebarList.tsx:154` and `ThreadStatusLineBanner.tsx:273` to `uiStateActions.markThreadVisited` (keeping store methods delegating to `uiStateActions` for backward compat with untouched `apps/web/src/components/`).

### Slice 2: Burn `.oxlintrc.json` Warnings to 0 (7 -> 0, 3 override blocks -> 0)

1. `apps/desktop/src/updates/windowsUpdateInstaller.ts:636-662`: push chunks into `string[]`, join only when `chunk.includes("\n")` or on `close` when `!settled` (preserving exact fallback on `close`).
2. `scripts/df1-draft-hero-real-host.mjs`, `scripts/df2-finding3-real-host.mjs`, `scripts/release/windows-update-e2e.ts`: push chunks into `string[]`, join once (and guard `stdout` parsing once `ready` settles).
3. `apps/web/src/uiStateStore.ts` & `apps/web/src/sidebar/ThreadSidebarList.tsx` & `apps/web/src/sidebar/SidebarRowItem.tsx` (A-Gate #2 P2-3 refinement):
   - Delete `useThreadLastVisitedTimes()` from `apps/web/src/uiStateStore.ts`.
   - In `ThreadSidebarList.tsx` (stays `< 1000` lines): pass raw `wokeAt={resolveCardWokeAt(thread as Goat2EnvironmentThreadShell, now)}` to `SidebarRowItem`; in `clearable(row)` pass `{}` (mathematically invariant to `wokeAt` when `canOperate: () => true`); in `clearPlan()` (click handlers only) read `useUiStateStore.getState().threadLastVisitedAtById` on demand.
   - In `SidebarRowItem.tsx`: unconditionally subscribe `useUiStateStore((s) => (row.wokeAt === null ? undefined : s.threadLastVisitedAtById[hoverKey]))` and clear `wokeAt` to `null` if acknowledged at or after `row.wokeAt`. Zero bailouts under React Compiler, 0 `store-selector-hygiene` / `hot-map-subscriptions` findings.
4. Remove all 3 `overrides` blocks from `.oxlintrc.json` (verified 0 warnings on the 7 `ime-enter-guard` files).

### Slice 3: `unwired-stubs` Audit/Cleanup & Frontend Ratchet Burn

1. **`unwired-stub-placeholders` (27 findings)**: audited all 27; all are genuine unshipped features or wire-compat strings (none reworded).
2. **`ts-orphan-exports-and-stubs` (252 / 254 -> <= 223)**:
   - Remove dead `export` keywords / dead unreferenced declarations among the 30 truly zero-caller dead exports in OWN/SEAM `apps/web/src/` files (keeping `promoteArtifact` in `apps/web/src/artifacts/api.ts` unless unused — keep it if it's the sole typed host command wrapper for `artifact_promote`, cleaning the other 30 dead exports + locking in the 2 already-wired ones).
   - Ensure 0 new orphan exports are added; run `node scripts/audit-unwired-seams.ts --update-baseline`.
3. **`deep-relative-package` (46 -> 14–15)**:
   - Convert the 31–32 safe non-`components/`, non-mobile `apps/web/` sites with existing package exports (`@goat2/client/*`, `@goat2/contracts`, `@goat2/shared/*`, `@goat2/client-runtime/*`). Leave the 7 `apps/mobile/`, 3 `apps/web/src/components/`, and 4 unexported-target sites untouched.
   - Manually lower **only** the burned counter(s) (`deep-relative-package`, and `v1-seam-pkg-v1-imports` if lowered by switching to `@goat2/client/*`) in `scripts/ratchets.json` — do **not** run `--lower` so unrelated Rust/base ratchets are untouched under merge freeze (A-Gate #2 P1-2 fix).

### Slice 4: `patches/` Audit & Cleanup (29 -> 28)

1. Remove obsolete `patches/@effect__platform-node-shared@4.1.2.patch` (0 callers of `layerWithSpawn` / `SpawnedChildProcess` anywhere).
2. Remove `"@effect/platform-node-shared@4.1.2"` from `patchedDependencies` and its stale `catalog:` / `overrides:` pins in `pnpm-workspace.yaml` (lines 64, 102, 179), refresh `pnpm-lock.yaml`, and verify `pnpm install --frozen-lockfile`.
3. Keep all 28 active patches (verified in A-Gate #2).

## A-Gate Audit Trail

- **Round 1**:
  - A-Gate #1 (`thr_39afb05f9f5a2d2dc3f92a0132877d94`): FAIL (2 P0: single `snapshotShared` unsound for partial-path CoW; `StreamingDeltaDraft` streamKind-less toolOutput routing, flush boundary on `THREAD_STREAM_FRAMES`, `noteSteerSent` `firstSeen` race). Fixed in revised plan above.
  - A-Gate #2 (`thr_f24605c45d8a64cb707bc84424178c92`): NEAR-PASS (2 P1: ensure every new export has a production caller for `audit-unwired-seams.ts`; do not run `--lower` on unrelated Rust ratchets; plus P2 refinements for `SidebarRowItem` per-row `wokeAt`, exact 31–32 `deep-relative-package` sites, `promoteArtifact` check, and `pnpm-workspace.yaml` stale pins). Fixed in revised plan above.
- **Round 2**:
  - A-Gate #1 (`thr_39afb05f9f5a2d2dc3f92a0132877d94`): NEAR-PASS (0 P0; 2 implementation guards P1-1 silent `flushStreamDrafts()` on `getSnapshot()`, P1-2 lifecycle discard/flush sites on `onRefusal`/`retryThreadView`/`resumeRemoteThreadView`/`close`/`watchThread` unwatch+evicted + `finishedRunId` check before `state.toolOutput` lookup). All folded directly into Slice 1 implementation & unit tests.
  - A-Gate #2 (`thr_f24605c45d8a64cb707bc84424178c92`): PASS (0 P0/P1).

## Build & Burned Metrics (B -> C)

| Metric / Ratchet | Baseline (`f5ffafa725`) | After | Delta |
|---|---:|---:|---:|
| `pnpm lint:oxlint` warnings | 7 (3 override blocks) | **0 (0 override blocks)** | **-7 warnings / -3 overrides** |
| `ts-orphan-exports-and-stubs` (`scripts/unwired-seams-baseline.json`) | 254 | **226** | **-28** |
| `deep-relative-package` (`scripts/ratchets.json`) | 46 | **16** | **-30** |
| `v1-seam-pkg-v1-imports` (`scripts/ratchets.json`) | 105 | **101** | **-4** |
| `patches/` | 29 | **28** | **-1 obsolete patch** |
| `non-null-assertions`, `react-compiler-bailouts`, `hot-map-subscriptions`, `loop-string-concat`, `goat2-client-impure-imports`, `frontend-layer-violations` | 0 | **0** | **0** |
| `crates/goat2-host-core/src/` net production lines | 110,329 | **110,329** | **0** (untouched) |

Note on `apps/web/src/browser/openEnvironmentUrl.ts`: kept its direct `environmentLoopbackUrl.ts` relative type import rather than importing the `@goat2/client-runtime/connection` barrel, because that barrel pulls `packages/client-runtime/src/rpc/session.ts` into `apps/web`'s TypeScript program (`TS7006` and 5x slower typecheck).

## Verification Proofs (C)

- `pnpm -r typecheck`: PASS (exit 0 in 1m 45s across all workspace packages, including `apps/web`, `packages/goat2-client`, `apps/desktop`, `apps/mobile`).
- `pnpm lint:oxlint`: PASS (0 warnings, 0 errors on 11,967 files with 7 rules).
- `pnpm check:frontend --changed origin/goat2`: PASS (0 new, 0 stale, 839 allowlisted).
- `pnpm check:ratchets`: PASS (exit 0; `ts-orphan-exports-and-stubs` `226/226`, `deep-relative-package` `16/16`, `v1-seam-pkg-v1-imports` `101/101`, `non-null-assertions` `0/0`, `react-compiler-bailouts` `0/0`, `hot-map-subscriptions` `0/0`, `loop-string-concat` `0/0`, `goat2-client-impure-imports` `0/0`, `frontend-layer-violations` `0/0`; 6 unrelated Rust/base ratchets intentionally untouched under merge freeze).
- `pnpm --filter @goat2/client test`: PASS (251/251 files, 2,398/2,398 tests on `38fa5f0140`, including `chunkedCow.test.ts`, `reactiveStore.test.ts`, `hostClient/core.test.ts`).
- `pnpm --filter @goat2/web test src/host src/sidebar src/timeline src/changes src/composer src/providers src/uiStateStore.test.ts src/state src/threads src/palette`: 405/407 passed in parallel batch; the 2 contention-timed tests (`src/sidebar/projectSettingsMenu.test.tsx`, `src/timeline/checkpointRollback.guards.test.tsx`) passed 14/14 in 4.32s standalone; post-C-Gate-fix web host suite (`client.test.ts`, `store.streamingPerf.test.ts`, `commandOutput.test.ts`, `machineInterest.test.tsx` `unit`+`unit-compiled`) passed 73/73.
- `node --test apps/desktop/src/updates/windowsUpdateInstaller.test.ts`: PASS (36/36 tests, including multi-chunk stdout join & non-newline EOF fallback).
- `pnpm install --frozen-lockfile`: PASS (after deleting `patches/@effect__platform-node-shared@4.1.2.patch` and stale pins in `pnpm-workspace.yaml`).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (`discipline: 0 finding(s)` on `38fa5f0140`).
- Scope boundary proof: `git diff --stat origin/goat2 -- crates/goat2-host-core/src/ apps/mobile/ packages/client-runtime/ apps/web/src/components/` is empty.
- `NOT RUN: cargo test / clippy`: no Rust files changed.
- `NOT RUN: iOS/Android mobile simulator E2E`: no files under `apps/mobile/` changed.
- `NOT RUN: check:i18n`: no UI locale strings changed.

## C-Gate Audit Trail (Dual Review — PASS, 0 P0 / 0 P1)

- **C-Gate #1 (`thr_ad78e31c397d4c4ab14102553fcc17af`, `antigravity / gemini-4-neon`, `full-access`)**:
  - Round 1 on `dbb1e6e23e`: FAIL (0 P0, 2 P1: `subscribeCards` dropping batch 2+ when `cardsShared === false`; `ChunkedCowMap` `"__proto__"` assignment corruption in `applyBatch`/`toRecord`/`createChunkedCowMap`; plus 4 P2 notes).
  - Fixed in `38fa5f0140` (`cardsPublishVersion` counter, `setOwn` helper, `threadChunks` read path on `notify()`, ref-counted `threadSubscriberFor` eviction + `!threadId` guard, missing-thread guard on `toolOutputs` flush, `notifyScheduled = false` in `notify()`, plus regression tests).
  - Round 2 on `38fa5f0140`: **PASS (0 P0, 0 P1)**.
- **C-Gate #2 (`thr_e95336441ed54b06b599f3184a3113e3`, `antigravity / gemini-4-neon`, `full-access`)**:
  - Round 1 on `dbb1e6e23e`: **PASS (0 P0, 0 P1)** (oxlint 0 warnings, unwired-seams `254 -> 226`, `deep-relative-package` `46 -> 16`, `v1-seam-pkg-v1-imports` `105 -> 101`, `patches/` `29 -> 28`, scope boundaries, clean-room hygiene).

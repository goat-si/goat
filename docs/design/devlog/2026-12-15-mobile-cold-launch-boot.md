# Mobile Cold-Launch Connection Boot Waits

## Goal

Reduce serial native IPC waits on first mobile cold launch before the first Pen host dial (`PenSocket.open()`) and before `connectionAtomRuntime` / `environmentCatalog.catalogValueAtom.isReady` unlocks cached bot names (`useKeptBotSummary`) and live bot roster requests (`listBots`), while preserving all pairing, ownership, account, Keychain, session, one-hop demand, offline, and teardown guards.

## Baseline & Audit Evidence

- **Baseline commit:** `4f6ac622f7` on `origin/goat2` (2026-12-15; includes `#6039 f228f8aa9b7`).
- **Strict scope:** `apps/mobile/src/{state/preferences*,connection/{catalog*,runtime*,one-hop-demand*,hubFailover*},App.tsx,deferred-startup-coordinators*}`, tests, and this devlog.
- **Cold-launch trace (inferred from reading code, independently confirmed by Phase A Neon audit and reproduced RED -> GREEN in `apps/mobile/src/connection/runtime.boot.test.ts`):**
  1. `apps/mobile/index.ts` -> `DeferredAppRoot` -> `apps/mobile/src/App.tsx` installs `appServiceDisposers` (`followKeptPerComputerCatalog` / `installKeptSummaryPersistence`), which subscribes to `environmentCatalog.catalogValueAtom` (`{ immediate: true }`) and starts `connectionAtomRuntime` building `layerConnection` (`apps/mobile/src/connection/runtime.ts:776-850`).
  2. **Duplicate serial `connectivity.status` native IPC before first host dial:** Inside `Connection.layerWithOptions`, `EnvironmentRegistry.makeWithOptions` (`packages/client-runtime/src/connection/registry.ts:289`) awaits `connectivity.status` (`Network.getNetworkStateAsync()` in `apps/mobile/src/connection/platform.ts:426-434`). Immediately afterward, `registry.start` creates the entry host supervisor, and `EnvironmentSupervisor.make` (`packages/client-runtime/src/connection/supervisor.ts:236`) awaited `connectivity.status` a **second serial time** before forking the connect loop (`PenSocket.open()`).
     - **Observed RED before fix (`apps/mobile/src/connection/runtime.boot.test.ts`):** resolving only the 1st `Network.getNetworkStateAsync()` IPC failed with `First Pen host dial did not start after 1st connectivity.status resolved (networkStateCalls=2)`.
  3. **Synchronous `BackgroundActivity.layerReporter` Keychain I/O blocking `connectionAtomRuntime` / `catalog.isReady`:** `layerConnection` (`apps/mobile/src/connection/runtime.ts:838`) synchronously merged `BackgroundActivity.layerReporter` (`apps/mobile/src/connection/background-activity.ts:118-216`), which awaited `storage.loadOrCreateAgentAwarenessDeviceId` (1 Keychain read on every cold launch; 2 serial Keychain IPCs plus dynamic `import("../lib/uuid")` on first install). While pending, `connectionAtomRuntime` could not finish building, blocking `environmentCatalog.catalogValueAtom.isReady` (and therefore cached bot summary reads and live `listBots` dispatch), even though Pen targets do not support `server.reportClientActivity` (`apps/mobile/src/connection/background-activity.ts:74-80`).
- **GOAT 1 comparison (inferred from reading code / Phase C review):** The Effect 4 mobile connection layer (`apps/mobile/src/connection/{runtime,platform,background-activity}.ts`, `packages/client-runtime/src/connection/{layer,registry,supervisor}.ts`) and Pen 2 / 1-hop boot path are GOAT 2-native with no GOAT 1 mobile connection runtime equivalent.

## Decisions

1. **Strictly boot-scoped connectivity coalescing (`withBootConnectivityCoalescing` in `apps/mobile/src/connection/runtime-boot.ts:16-56`, wired at `apps/mobile/src/connection/runtime.ts:780-804`) — lane + coordinator decision (2026-12-15):**
   - **Rejected:** a 1-second Clock-based TTL cache across post-boot reads (risk of replaying stale online/offline across foreground wakes).
   - **Chosen:** wrap `Connectivity.Connectivity` inside `Layer.suspend(...)` strictly for the build lifetime of `Connection.layerWithOptions(...)`.
   - `layerEndBoot` (`Layer.effectDiscard(Effect.sync(endBoot))`) runs strictly after the wrapped `layer` finishes building (confirmed via Effect 4 sequential `Layer.provideMerge` / `Layer.provide` chaining) and `Effect.addFinalizer(() => Effect.sync(endBoot))` runs on build failure/interruption, permanently setting `bootActive = false` and `bootStatus = null` (0 ms post-boot TTL).
   - Passive `Stream.tap` on `connectivity.changes` increments `generation` and clears `bootStatus = null` without creating extra subscriptions or wakes; `"unknown"` is never cached; in-flight `status` reads overtaken by a `changes` event (`generation !== startGen`) are not cached.
   - Reduces blocking `Network.getNetworkStateAsync()` calls before first Pen host dial from **2 -> 1**.
2. **Scope-owned background attachment for `BackgroundActivity.layerReporter` (`forkLayerInScope` in `apps/mobile/src/connection/runtime-boot.ts:63-79`, wired at `apps/mobile/src/connection/runtime.ts:841-849`) — lane + coordinator decision (2026-12-15):**
   - `BackgroundActivity.layerReporter` has `ROut = never` (side-effect-only presence reporter).
   - `forkLayerInScope` runs `Layer.buildWithScope(layer, scope)` inside `Effect.forkIn(scope)`, preserving exact `Scope` finalizer and interruption lifetimes for all `AppState`, `GoatBackgroundQuiesce`, Low Power Mode listeners, and the debounced stream fiber on both early `Scope.close` (while Keychain I/O is pending) and post-completion `Scope.close`.
   - Never fails silently: `Effect.tapCause` logs any typed failure or defect via `Effect.logWarning(label, { cause })` while staying quiet on clean `Scope.close` interruption (`Cause.hasInterruptsOnly`).
   - Reduces blocking Keychain IPCs before `connectionAtomRuntime` / `catalog.isReady` from **1-2 -> 0** (and removes first-install dynamic `uuid` import from the critical boot path).
3. **Helper extraction into `apps/mobile/src/connection/runtime-boot.ts` — lane decision (2026-12-15):**
   - Keeps `apps/mobile/src/connection/runtime.ts` at 938 lines (below the 1,000-line `mobile-file-lines-over-1000` ratchet) and cleanly isolates unit-testable boot helpers within the `connection/runtime*` strict scope.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_botopen1215_boot` | `boot` lane | `apps/mobile/src/connection/runtime{,-boot}.ts`, boot tests, devlog | branched from `origin/goat2` `4f6ac622f7` (2026-12-15) |

## Verification Proofs

All checks below were observed on the final working tree (before commit; re-verified after Phase C test hardening):

- **RED before fix (observed):** `pnpm --filter @goat/mobile test --maxWorkers=3 src/connection/runtime.boot.test.ts` -> **FAIL** (`First Pen host dial did not start after 1st connectivity.status resolved (networkStateCalls=2)`).
- **Targeted mobile tests + startup/compiler/Hermes/freeze/graph suites (observed):**
  - Command: `pnpm --filter @goat/mobile test --maxWorkers=3 src/connection/runtime-boot.test.ts src/connection/runtime.boot.test.ts src/connection/runtime.test.ts src/connection/background-activity.test.ts src/connection/storage.test.ts src/connection/one-hop-demand.test.ts src/connection/one-hop-demand.registry.test.ts src/connection/one-hop-demand.viewed.test.ts src/connection/hubFailover.test.ts src/state/preferences.test.ts src/deferred-startup-coordinators.test.tsx src/startupModuleGraph.test.ts src/reactCompilerCoverage.test.ts src/hermesRuntimeSafety.test.ts src/freezeGuard.test.ts src/dependency-graph.test.ts`
  - Result: **PASS** — `16 passed (16)`, `2249 passed (2249)`, `0 failed`, `0 skipped` (48.66s), including:
    - `src/connection/runtime.boot.test.ts` (2 tests): online first dial after 1 connectivity IPC + `catalog.isReady` while `BackgroundActivity` Keychain read is pending; offline cold boot stays parked offline, dials immediately on `offline -> online`, attaches deferred reporter listener, and cleans up all native listeners to `0` on `registry.dispose()`.
    - `src/connection/runtime-boot.test.ts` (9 tests): boot coalescing + 0 ms post-boot live reads + zero eager `changes` subscription; initial offline + mid-boot `offline -> online`; mid-boot `online -> offline`; in-flight `status` overtaken by `changes`; `"unknown"` never cached + fresh build isolation; mid-build failure finalizer disables coalescing; `forkLayerInScope` post-completion and early `Scope.close` zero-leak cleanup with real `BackgroundActivity.layerReporter`; non-silent warning logging on typed failure and defect with 0 warnings on clean interruption.
- **Typecheck (observed):** `pnpm --filter @goat/mobile typecheck` (`tsc --noEmit`) -> **PASS** (0 errors).
- **Frontend layers (observed):** `python3 scripts/check-frontend-layers.py` -> **PASS** (`6554 files, 13836 cross-unit imports, 835 allowlisted, 0 new, 0 with more sites, 0 stale, 0 added to the allowlist`).
- **Lint (observed):** `pnpm lint:oxlint` -> **PASS** (`Found 0 warnings and 0 errors.` on `12635 files`).
- **Ratchets (observed):** `pnpm check:ratchets` -> **PASS** (`11939 source files scanned`, `mobile-file-lines-over-1000: 26/26`, `frontend-layer-violations: 0/0`, `mobile-unsafe-dynamic-imports: 1/1`, 0 regressions).
- **React Compiler bailouts (observed):** `node scripts/react-compiler-bailouts.ts apps/mobile/src/connection/runtime.ts apps/mobile/src/connection/runtime-boot.ts` -> **PASS** (`CLEAN: 0 bailout(s) in 2 file(s)`).
- **Phase C independent Neon audit (reported by Phase C reviewer, 2026-12-15):** **PASS** (`0 P0, 0 P1; 1 P2, 2 P3` — all three test-only hardening items fixed and re-verified green above).

- `NOT RUN:` full `@goat/mobile` test suite beyond the 16 targeted test files above (2,249 tests ran).
- `NOT RUN:` native iOS/Android Release/Hermes builds, simulator/emulator paired E2E, physical device cold-launch wall-clock measurement (out of lane scope; parent handles paired build).
- `NOT RUN:` `ci:mobile` GitHub Actions workflow, PR creation, or merge (no PR/merge/release in this lane).

## Open Gaps

Ordered by expected cold-launch impact (all outside this lane's strict write scope — documented for follow-up lanes):

1. **[P1 — Cold-launch critical path before `EnvironmentRegistry` starts] `apps/mobile/src/lib/runtime.ts` / `apps/mobile/src/persistence/mobile-database.ts` / `apps/mobile/src/connection/platform.ts`:** `ConnectionPlatform.layer` depends on `Runtime.layer`, whose `MobileDatabase.layer` runs async SQLite open + WAL/PRAGMAs + exclusive `CREATE TABLE` transaction + `PRAGMA optimize=0x10002` before `EnvironmentRegistry` can initialize and issue the first Pen host dial. Decoupling or deferring non-essential DB setup/optimize off the connection boot path requires changes outside `connection/runtime*`.
2. **[P2 — iOS duplicate preferences load] `apps/mobile/src/App.tsx:106` vs `apps/mobile/src/state/preferences.ts` (`apps/mobile/src/persistence/mobile-preferences.ts` / `workspace-selection-store.ts`):** On iOS, `hydrateWorkspaceSelections()` calls `imperative.ts:loadPreferences()` separately from `mobilePreferencesAtom`, causing two serialized `MobilePreferencesStore.load` reads behind `Semaphore(1)`. Deduplicating requires modifying `mobile-preferences.ts` or `workspace-selection-store.ts` (outside strict scope).
3. **[P3 — Reinstall / missing hot-shell metadata fallback] `apps/mobile/src/connection/catalog-store.ts`:** When `CATALOG_METADATA_KEY` is missing (reinstall or cleared hot-shell DB), `restorePenTargets` (`catalog-store.ts:395`) reads Keychain entries serially via `machines.list()`, and `loadShardedSecrets` (`catalog-store.ts:316-356`) loads credentials then DPoP tokens serially (zero impact on Pen-only returning launches). Any optimization must strictly preserve `CONNECTION_CATALOG_KEY` / future-schema guards and never write an empty authoritative local catalog on transient Keychain failure.

# Mobile Fleet Churn & Render-Loop Hardening (`BotsTabScreen` 8/10 Online + Working Bot)

## Goal
Eliminate high-CPU render storms and unnecessary recomputations inside the mobile fleet hook/model layer (`apps/mobile/src/features/fleet/{useFleetMachines,fleetModel,MachinePill}*`) when 8/10 machines are online and a single GOAT bot is Working, without mislabeling, stale permission/revocation leaks, or hiding any Plane ① machine counters.

## Baseline & Audit Evidence
- **Baseline commit:** `ad8c76bf4a` (`origin/goat2`, 2026-12-15).
- **Work class:** C2 (owned mobile fleet hook + model + tests; no wire contract or host changes).
- **Reported symptom (user screenshot / coordinator, 2026-12-15):** iOS `BotsTabScreen` showing 8/10 machines online and a single GOAT bot Working freezes. Coordinator already isolated `MainBotFace` out of `BotsTabScreen`; sibling lanes handle roster, skeleton, history, and connections.
- **Owned scope:** `apps/mobile/src/features/fleet/{useFleetMachines,fleetModel,MachinePill}*` + tests + this devlog.

### Owned-Scope Root Causes (Observed from source + Metro Babel/React Compiler output + red-first tests at `ad8c76bf4a`)
1. **`usePeerLabels` 2x render storm per fleet frame (`apps/mobile/src/features/fleet/useFleetMachines.ts:444-472`):**
   - Effect 2 (`[scope, snapshots]`) unconditionally called `setHeld((previous) => ({ scope, peers: new Map(...) }))` on every `fleetSnapshots` publish whenever `entries.size > 0`, even when peer membership `{ nodeId, name, off }` was 100% unchanged (and even though `held` is never read while `snapshots` already covers that transport).
   - Observed red-first proof: 15 counter deltas across 8/10 online machines caused **30** component renders (2.0x storm) instead of 15. (Even returning `previous` from a functional updater still invokes the component function in React 19; gating on an effect-only `heldRef` avoids scheduling `setHeld` altogether when membership is unchanged.)
2. **React Compiler dropped all derivation memoization in `useFleetMachines` (`apps/mobile/src/features/fleet/useFleetMachines.ts:492-541`):**
   - Observed from Metro iOS release Babel/React Compiler output: `useFleetMachines` compiled to `_c(4)`, caching only `resolveHotShellSnapshotAtom()` and `environments` (gated on whole `workspace`, not `workspace.environments`) and dropping all memoization from line 514 onward because `activity` was built before the `usePeerLabels` hook call and followed by mutable `Set` allocations.
   - Observed red-first proof: 6 unrelated parent re-renders returned **6 distinct `FleetMachineSummary[]` references**, invalidating `BotsTabScreen`'s compiled memo scope (`$[29] !== fleetMachines`) on every minute-clock, inbox, or roster tick.
3. **Unfiltered `subscribeMobileFleetSnapshots` woke on `liveHeads`-only churn (`apps/mobile/src/features/fleet/useFleetMachines.ts:498-502`):**
   - `sameFleetMembers` in `packages/goat2-client/src/fleet.ts:175` publishes whenever `liveHeads.contentHash` changes (30s activity buckets, running thread titles/status across 8 online machines), yet `useFleetMachines` never reads `liveHeads`.
   - Observed red-first proof: 20 `liveHeads`-only `fleet_delta` frames caused **40** renders (20 × 2x `usePeerLabels` storm) instead of **0**.
4. **`createBoundedFleetThreadShellsAtom` scanned & retained all idle local threads (`apps/mobile/src/features/fleet/useFleetMachines.ts:75-135`):**
   - Every working-bot streaming card tick rebuilt `environmentThreadIndexAtom(homeEnvId)`, re-evaluating `fleetActivityKey` (`isFleetThreadWaiting` + `isFleetThreadWorking`) across all `T` threads (including idle/archived/deleted local threads) and comparing `keys` positionally.
   - Observed red-first proof: 1 working bot + 1 remote idle + 50 plain idle local threads retained **52** threads instead of **<= 2**, and idle churn emitted new atom values.
5. **Over-broad workspace / hot-shell subscriptions & unpaused off-screen iOS tabs (`apps/mobile/src/features/fleet/useFleetMachines.ts:495-502`):**
   - Subscribed to full `useWorkspaceState()` (even when `options.environments` was supplied or only `workspace.state` changed), raw `hotShellSnapshotAtom` (observed red-first: 10 non-machine `cards`/`composerDrafts`/`cursors`/`savedAt` writes caused **10** renders instead of **0**), and stayed subscribed in hidden retained iOS tabs (`NativeWorkspaceTabActivityContext.active === false`, observed red-first: 10 hidden counter deltas caused **20** renders instead of **0**).
6. **O(T × M) linear scans in `buildFleetMachineSummaries` and `fleetSnapshotEnvironments` (`apps/mobile/src/features/fleet/fleetModel.ts:452-465`, `useFleetMachines.ts:374`):**
   - Inner `environments.some(...)` / `environments.find(...)` scans ran per thread, and `computeFleetActivityCounts` scanned all threads even when every non-`switched_off` machine already carried authoritative Plane ① `hostCounts`.

### Out-of-Scope Evidence Reported to Coordinator (Not Modified Here)
- `apps/mobile/src/state/threads.ts:557` -> `decisionInbox.summaryAtom` reads `environmentThreadShells.quietThreadShellsAtom` (`packages/client-runtime/src/state/threadShell.ts:475-479`), fanning in across all enabled environments (not capped at `MAX_LIVE_MACHINES`).
- `apps/mobile/src/features/workspace/BotsTabScreen.tsx:216` -> `useBotStatus` subscribes to unthrottled `threadShellAtom`, re-rendering `PinnedBotFace` on every working-bot streaming delta; `BotsTabScreen` also calls `useMobileGoatBotHomeMode` / `useEnvironments` 3x per render.
- `packages/goat2-client/src/fleet.ts:86-90` -> `projectSortedFleet` re-projects every machine with fresh `work` objects on every single-machine `fleet_delta`.

## Decisions
1. **Effect-only `heldRef` + `recordedGeneration` WeakMap in `usePeerLabels` (`useFleetMachines.ts`):** Skip scheduling `setHeld` when `{ nodeId, name, off }` membership for `scope` is unchanged; key persistence deduplication by `displayStore.generation(id)` so revocations/re-writes under a new generation always persist.
2. **Relevant-field projection over `getMobileFleetSnapshots` (`getFleetMachineSnapshots`):** Ignore `liveHeads`, `sample`, `lastSeenAt`, `path`, `version`, and `cached` while preserving `environmentId`, `localNodeId`, `nodeId`, `name`, `state`, `fleetMachineState`, `fleetMachineOnline`, `hidden`, `work.running`, `work.attention`, and full `sameThreadCounters(work.counters)` verbatim (zero counters hidden, `#4438` hidden and `#4778` switched_off preserved).
3. **Unified visibility & background-pause gating (`useFleetSubscriptionActive`):** Gate `useVisibleFleetSnapshots`, `usePeerLabels` (`useDisplayGenerations(active ? ids : EMPTY_ENVIRONMENT_IDS)` + both effects + cached emission), `useFleetWorkspaceEnvironments`, `useFleetActivitySource`, `hotShellSnapshotAtom`, and `fleetSnapshotEnvironments(..., pruneCounters = active)` on active visibility so hidden/backgrounded tabs perform 0 renders, never re-stamp revoked peers under a post-revocation generation, never overwrite `held.current` on `visible: false -> true` during background pause, and never prune shared `sessionFleetHostCounters` with stale frozen snapshots.
4. **React Compiler–cached pure derivation (`deriveFleetMachineSummaries`):** Move pure summary computation after all hooks inside `useMemo`, verified via Metro Babel/React Compiler AST inspection (`5 CompileSuccess`, `0 CompileError`/`CompileSkip`, `deriveFleetMachineSummaries` inside `$` memo guard).
5. **WeakMap classification + canonical keys in `createBoundedFleetThreadShellsAtom`:** Cache `{ shell, active, key, remoteNodeKey }` per `OrchestrationV2ThreadShell`, drop plain idle/archived/deleted local threads, key remote fallbacks by `${environmentId}\0${nodeId}`, and sort keys for order-independent stability.
6. **O(T + M) `buildFleetMachineSummaries` & fast-path count skip (`fleetModel.ts`):** First-match `envById` map lookup, single `isFleetThreadWaiting` check per thread, skip `computeFleetActivityCounts` when all non-`switched_off` environments carry `hostCounts` and no remote environments were synthesized, and idempotent `selectFleetMachine` / scoped `selectMobileFleetMachine` calls.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_botopen1215_freeze` | Mobile Fleet Churn lane | `apps/mobile/src/features/fleet/{useFleetMachines,fleetModel}*` + churn tests + devlog | Base `ad8c76bf4a`; verified head committed on `goat2_botopen1215_freeze` (2026-12-15) |

## Verification Proofs
- **Red-first repro on baseline `ad8c76bf4a` (`pnpm --filter @goat/mobile exec vp test run src/features/fleet/useFleetMachines.churn.test.tsx`):**
  - 7 / 7 failed RED: 30 vs 15 renders on 15 counter deltas; 40 vs 0 renders on 20 `liveHeads`-only deltas; 6 distinct array refs on 6 unrelated parent renders; 10 vs 0 renders on 10 non-machine `hotShellSnapshotAtom` updates; 20 vs 0 renders on 10 hidden-tab deltas; 52 vs <= 2 retained threads in `createBoundedFleetThreadShellsAtom`; `[]` vs `[true]` React Compiler cache check.
- **Independent Neon Review (2 rounds):**
  - R1 (`09c6cd8a`): FAIL — caught 1 P1 (revoked peers resurfacing via live `useDisplayGenerations` against frozen snapshots in hidden/backgrounded tabs), 2 P2s (`visible: false -> true` overwriting `held.current` during background pause; hidden consumer pruning shared `sessionFleetHostCounters`), and 3 P3s (`recorded` WeakSet across generation bump; duplicate `envById` first-match; remote rename fallback key). All 6 findings fixed and covered by 3 new regression tests.
  - R2 (`8ab4ee17`): **PASS** (0 P0, 0 P1; 1 non-blocking fix-forward P2 noted under Open Gaps; P3 test timer tightened to bounded poll).
- **Post-fix fresh runs on final code:**
  - `pnpm --filter @goat/mobile exec vp test run src/features/fleet/ src/features/workspace/BotsTabScreen.test.tsx src/features/workspace/InboxTabScreen.test.tsx src/features/workspace/LibraryTabScreen.test.tsx src/features/home/ThreadListFilters.test.tsx src/features/settings/SettingsEnvironmentsRouteScreen.test.tsx src/features/workspace/AccountMenuPopover.test.tsx src/connection/fleet-perf.test.tsx` -> **12/12 files passed, 142 passed, 1 skipped (opt-in `measures`), 0 failed**.
  - `pnpm --filter @goat/mobile exec vp test run src/reactCompilerCoverage.test.ts -t "features/fleet"` -> **6/6 fleet files passed (0 bailouts)**.
  - `pnpm --filter @goat/mobile exec vp test run src/hermesRuntimeSafety.test.ts src/colorClassCoverage.test.ts src/startupModuleGraph.test.ts` -> **3/3 files passed, 111/111 tests passed**.
  - `pnpm --filter @goat/mobile typecheck` -> exit `0`.
  - `pnpm lint:oxlint apps/mobile/src/features/fleet/useFleetMachines.ts apps/mobile/src/features/fleet/fleetModel.ts apps/mobile/src/features/fleet/MachinePill.tsx apps/mobile/src/features/fleet/useFleetMachines.churn.test.tsx` -> `Found 0 warnings and 0 errors`.
  - `pnpm check:ratchets` -> exit `0` (`mobile-file-lines-over-1000: 26/26`, `non-null-assertions: 0/0`, `casts-to-any: 0/0`, `frontend-layer-violations: 0/0`).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)`.
- `NOT RUN:` iOS Simulator Release Hermes boot / populated screenshot (Linux lane without Xcode/iOS Simulator; coordinator owns macOS simulator verification prior to merge), full `pnpm -r typecheck` / full 1,100-file mobile suite (scoped to mobile package typecheck + touched/caller/guard/perf suites on this lane).

## Open Gaps
1. **Fix-forward P2 (non-blocking, noted in R2 review):** When a visible screen is displaying offline cached peers (`fleetSnapshots = []`, `held` populated) and backgrounds, `active: true -> false` drops `cached` to `[]` until `afterPaint` on warm resume (data recovers cleanly and revocation remains airtight).
2. **Out-of-scope follow-ups for coordinator/sibling lanes:** `decisionInbox.summaryAtom` -> `quietThreadShellsAtom` unbounded fan-in (`state/threads.ts:557`), `BotsTabScreen` `useBotStatus` unthrottled `threadShellAtom` (`BotsTabScreen.tsx:216`) + 3x `useMobileGoatBotHomeMode`, and `packages/goat2-client/src/fleet.ts:86-90` `projectSortedFleet` structural sharing.

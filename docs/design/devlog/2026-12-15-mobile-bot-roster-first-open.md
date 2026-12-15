# Mobile Bot Roster First-Open Latency & `#6039` Live Path

## Goal

Render multiple real main and member Bot rows on mobile (`BotsTabScreen`) as early as safely possible on launch across iOS and Android, without placeholder/main-only fallbacks, without weakening keychain/account/grant/refusal/purge fences, without adding cross-mount reuse or pooled caches, and while eliminating redundant RPCs, keychain roundtrips, SQLite waits, and fleet-wide re-renders.

## Baseline & Audit Evidence

- **Base commit**: `f228f8aa9b` (`goat2` incl. `#6039` Fleet Hub election & Bot Home sync), audited on 2026-12-15.
- **Measured before/after evidence** (observed via mounted unit/react tests in [`apps/mobile/src/features/goat-bot/useMobileBotRoster.perf.test.tsx`](../../../apps/mobile/src/features/goat-bot/useMobileBotRoster.perf.test.tsx) and [`apps/mobile/src/features/goat-bot/keptSummaryPersistence.test.tsx`](../../../apps/mobile/src/features/goat-bot/keptSummaryPersistence.test.tsx); red on `f228f8aa9b`, green on `90d86ed0af`):
  1. **Slow `asks` read blocked first bot names**:
     - *Before (`f228f8aa9b`, inferred & observed)*: `useOfflineBotSummary` awaited `restore(bots)` and `restore(asks)` in `Promise.all` before setting `held`, and each `restore` queued its own `serialized()` turn (`keptSummaryStore.ts`), so `roster.bots` remained `[]` (`restoring: true`) while `asks` SQLite read was pending.
     - *After (`90d86ed0af`, observed)*: `restorePair` ([`apps/mobile/src/features/goat-bot/keptSummaryStore.ts:254-281`](../../../apps/mobile/src/features/goat-bot/keptSummaryStore.ts#L254-L281)) runs `recoverInvalidations` once and reads `bots` + `asks` concurrently in one `serialized()` turn, emitting `onBots` immediately as soon as `bots` finishes. `roster.bots` renders `["GOAT", "Scout", "Echo"]` (`restoring: false`) before `asks` resolves, then merges `summary.asks`.
  2. **Duplicate cold-launch `scopes()` & serial invalidation probes across concurrent consumers**:
     - *Before (`f228f8aa9b`, observed)*: Simultaneous mounts of `useMobileBotRoster`, `useMobileGoatBotModeWithOfflineSummary`, and `useMobileOpenAsks` on the same selected computer triggered `persistence.scopes()` 3 times and 12 serial invalidation checks.
     - *After (`90d86ed0af`, observed)*: Concurrent mounted consumers deduplicate within the same registry/scope/revision via `inFlightSelectedRestores` ([`apps/mobile/src/features/goat-bot/useOfflineBotSummary.ts:87-98`](../../../apps/mobile/src/features/goat-bot/useOfflineBotSummary.ts#L87-L98)), reducing `scopes()` to 1 call and invalidation checks to 2 parallel calls (`null` + `id` in `recoverInvalidations`, [`apps/mobile/src/features/goat-bot/keptSummaryStore.ts:154-168`](../../../apps/mobile/src/features/goat-bot/keptSummaryStore.ts#L154-L168)). Unmount + remount still re-runs `scopes()` (2nd call), preserving fresh keychain/account verification.
  3. **Serial Pen SecureStore/Keychain IPCs**:
     - *Before (`f228f8aa9b`, observed)*: `penScope(target)` awaited `records.read`, `records.ids`, and `nativeSecretStore.getItemAsync` serially (max concurrency `1`), and `resolveScopes` resolved routes sequentially.
     - *After (`90d86ed0af`, observed)*: `penScope` ([`apps/mobile/src/features/goat-bot/keptSummaryPersistence.ts:102-141`](../../../apps/mobile/src/features/goat-bot/keptSummaryPersistence.ts#L102-L141)) issues all three keychain reads in one `Promise.all` wave (observed max concurrency `>= 3`), `resolveScopes` ([`apps/mobile/src/features/goat-bot/keptSummaryPersistence.ts:209-219`](../../../apps/mobile/src/features/goat-bot/keptSummaryPersistence.ts#L209-L219)) resolves Pen targets concurrently, and `scopes()` runs `readAccount()` alongside `resolveScopes`.
  4. **Fleet-wide catalog/connection churn discarding or re-running restores**:
     - *Before (`f228f8aa9b`, observed)*: `useOfflineBotSummary` subscribed to whole-fleet `connectedEnvironmentsAtom` and `environmentCatalogAtom`; an unrelated peer's catalog or connection update discarded an in-flight restore and forced a 2nd `scopes()` pass.
     - *After (`90d86ed0af`, observed)*: Single-environment scoped atoms (`environmentConnectedAtom` and `catalogEntryAtom`, [`apps/mobile/src/features/goat-bot/useOfflineBotSummary.ts:30-50`](../../../apps/mobile/src/features/goat-bot/useOfflineBotSummary.ts#L30-L50)) isolate unrelated peers, so in-flight restore finishes on try 1 (`scopes()` called 1x) and post-restore peer churn triggers 0 extra restores.
  5. **`#6039` pooled live path duplicate unfenced `listBots` RPC + unused `slackSettings` RPC**:
     - *Before (`f228f8aa9b`, observed)*: On `#6039` pooled live path, mounting `useMobileBotRoster` fired 2 distinct `listBots` RPCs — the fenced `{ includeDeleted: true, expectedPoolOwner }` call AND a duplicate unfenced `{ includeDeleted: true }` call triggered by `useComputerReadable` / `useKeptBotSummary` — plus an unused `slackSettings` RPC on `BotsTabScreen`, and did not expose `homeBotRef` or `poolRoute`.
     - *After (`90d86ed0af`, observed)*: `useKeptPerComputer` threads `poolOwner` through `scopedReadKey`/`parseScopedKey`, `readableAtom`, `startingOverAtom`, `useKeptRead`, `useComputerReadable`, and `useComputerStartingOver` ([`apps/mobile/src/features/goat-bot/useKeptPerComputer.ts:60-125`](../../../apps/mobile/src/features/goat-bot/useKeptPerComputer.ts#L60-L125)), skips `keptAtom` when `retention === "live-only"`, and `useOfflineBotSummary` unsubscribes atoms when `!visible` ([`apps/mobile/src/features/goat-bot/useOfflineBotSummary.ts:154-169`](../../../apps/mobile/src/features/goat-bot/useOfflineBotSummary.ts#L154-L169)). Only the 1 fenced `listBots` RPC runs; `{ includeSlack: false }` skips `slackSettings`; `useMobileBotRoster` exposes `homeBotRef` and `poolRoute` ([`apps/mobile/src/features/goat-bot/useMobileBotRoster.ts:100-101,117-122,203-216`](../../../apps/mobile/src/features/goat-bot/useMobileBotRoster.ts#L100-L122)); and `useMobileGoatBotHomeMode` removes the duplicate `resolveGoatBotHomeSelection` call and stabilizes `usePoolRoute` ([`apps/mobile/src/features/goat-bot/useMobileGoatBotHomeMode.ts:37-156`](../../../apps/mobile/src/features/goat-bot/useMobileGoatBotHomeMode.ts#L37-L156)).

## Decisions

1. **Narrowed scope to `BotsTabScreen` roster/summary hooks (coordinator decision, 2026-12-15)**:
   - Keep changes strictly inside `apps/mobile/src/features/goat-bot/{keptSummaryStore,keptSummaryPersistence,useOfflineBotSummary,useKeptPerComputer,useMobileGoatBotHomeMode,useMobileBotRoster}.ts` + tests + devlog. Do not edit `BotsTabScreen.tsx`, `MobileBotHomeList.tsx`, `MobileBotRosterPanel.tsx`, `MobileBotRosterView.tsx`, `OfflineBotRoster.tsx`, `state/threads.ts`, navigation, tap, or chat paths (owned by coordinator).
   - Add `{ includeSlack?: boolean }` (default `true`) and expose `homeBotRef` (`= home.botRef`) and `poolRoute` on `useMobileBotRoster` so coordinator can wire `BotsTabScreen` cleanly without extra calls.
2. **No cross-mount reuse cache and no new pooled cache (coordinator + security rule, 2026-12-15)**:
   - Deduplication is strictly in-flight among concurrently mounted readers sharing the same registry, environment, revision, route, and pairings; unmount/remount or foreground return always re-verifies `persistence.scopes()`.
   - Pooled `#6039` routes stay `"live-only"` with no new disk or memory cache.
3. **Independent Neon audit Round 1 (`REQUEST_CHANGES`) -> Round 2 (`APPROVE`) (2026-12-15)**:
   - Round 1 identified 2 P1 fencing bugs and 3 P2 edge cases; all 5 were fixed in `90d86ed0af` with regression tests and approved in Round 2:
     - **P1 #1**: Clear `held` whenever `!visible` (`useOfflineBotSummary.ts:186-192`) so unsubscribing `routeAtom` cannot resurrect pairing A across `A -> hidden -> B -> unprepared -> visible`, and remove `alreadyVerified` so foreground/visibility return always re-runs `persistence.scopes()`.
     - **P1 #2**: Evict `inFlightSelectedRestores` entry in cleanup as soon as `flight.botsListeners.size === 0` (`useOfflineBotSummary.ts:364-370`) so an orphaned flight is never reused across unmount + remount.
     - **P2 #3**: Add `allSettledValues` (`keptSummaryStore.ts:142-152`) so `serialized()` never releases its queue tail while a sibling storage read/remove is still running after a rejection.
     - **P2 #4**: Restrict `preserveExistingAsks` in `commitIfCurrent` (`useOfflineBotSummary.ts:248-272`) to merge fresh `bots` with `previous.summary.asks` only when `selected`, `environmentId`, `bots.scope`, `account`, `route`, `samePairings`, and `previous.valid()` all match.
     - **P2 #5**: Encode `scopedReadKey`/`parseScopedKey` with `JSON.stringify`/`JSON.parse` (`useKeptPerComputer.ts:60-87`) instead of `"|"` delimiters.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_botopen1215_roster` | Mobile Bot roster perf lane (branched from `f228f8aa9b`) | `apps/mobile/src/features/goat-bot/` roster/summary hooks, tests, devlog | `0eca82a0d3` (initial perf slice), `90d86ed0af` (Neon audit fixes; approved Round 2), tip = devlog commit (2026-12-15) |

## Verification Proofs

All checks below ran on code tip `90d86ed0af` (observed now on 2026-12-15):

- `./scripts/disk-preflight.sh` -> exit `0` (`325 GB` free, kache `2.4.0` ok).
- `pnpm --filter @goat/mobile typecheck` -> exit `0` (`tsc --noEmit`).
- `pnpm lint:oxlint apps/mobile/src/features/goat-bot/keptSummaryStore.ts apps/mobile/src/features/goat-bot/keptSummaryPersistence.ts apps/mobile/src/features/goat-bot/keptSummaryPersistence.test.tsx apps/mobile/src/features/goat-bot/useOfflineBotSummary.ts apps/mobile/src/features/goat-bot/useKeptPerComputer.ts apps/mobile/src/features/goat-bot/useMobileGoatBotHomeMode.ts apps/mobile/src/features/goat-bot/useMobileBotRoster.ts apps/mobile/src/features/goat-bot/useMobileBotRoster.perf.test.tsx` -> exit `0` (`0 warnings, 0 errors`).
- `pnpm --filter @goat/mobile test --maxWorkers=6 src/features/goat-bot/ src/features/workspace/BotsTabScreen.test.tsx src/startupModuleGraph.test.ts` -> exit `0` (`163 files passed, 1675 tests passed`, including `useMobileBotRoster.perf.test.tsx` and `startupModuleGraph.test.ts`).
- `pnpm --filter @goat/mobile test --maxWorkers=6 src/reactCompilerCoverage.test.ts` -> exit `0` (`1 file passed, 2043 tests passed`, `0` React Compiler bailouts).
- Independent Neon audit (`gemini-4-neon`, high reasoning) Round 2 on `90d86ed0af` -> `APPROVE` (0 P0/P1/P2 findings remaining; verified `typecheck` + 6 targeted test suites = 126 tests).

**NOT RUN:**
- iOS Simulator / Android emulator paired E2E and physical device startup profiling (explicitly out of lane scope; owned by parent coordinator).
- Full `apps/mobile` test suite outside `src/features/goat-bot/`, `src/features/workspace/BotsTabScreen.test.tsx`, `src/startupModuleGraph.test.ts`, and `src/reactCompilerCoverage.test.ts`.
- Workspace-wide `pnpm -r typecheck`, `apps/web`, `apps/desktop`, Rust workspace (`cargo test`), and Go Pen suites (not touched by this diff).

## Open Gaps

1. **Coordinator integration in `BotsTabScreen.tsx` (owned by parent)**: Wire `useMobileBotRoster({ includeSlack: false })`, consume the exposed `homeBotRef` and `poolRoute`, and combine with coordinator-owned first-mount gates, tap/navigation, `NewBotSheet`, and `state/threads` changes.
2. **Paired Simulator/Emulator & real-device cold-start verification (owned by parent)**: Boot Release Hermes builds on iOS Simulator (`GOAT Dev iPhone`) and Android emulator (`goat-dev`) paired via `scripts/mobile-paired-e2e.ts` to capture live startup timing and PR evidence screenshots once integrated.

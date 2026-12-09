# Part 3 slice 4F: connection lifecycle and snapshot cache core in @goat2/client

## Goal
The web host client's connection lifecycle (state transitions, reconnect resubscription, full card sync, disconnect
reset) and its snapshot/cache core (card draft, card watcher clock, cache payload, debounced cache store) are one pure
implementation in `@goat2/client` that Web and Mobile can share, with no DOM, React, Electron or React Native imports.

## Baseline & Audit Evidence
- Baseline `2b25323297` (origin/goat2, 2026-12-09). Observed: `apps/web/src/host/client/connection.ts` 301 lines,
  `snapshot.ts` 208, `cache.ts` 67; `host-client-lines` 5796 / 5796.
- Inferred from reading code: the five deferred remote panel loops in `connection.ts` were one algorithm with different
  machine lookups and error sinks; the closed path repeated the same detach and settle loops per watch and waiter kind.

## Decisions
- New modules `packages/goat2-client/src/connectionLifecycle.ts` and `snapshotCache.ts`. Timers, the clock,
  microtasks, idle callbacks, storage and the pagehide flush come in through ports (`TimerPort`, `StoragePort`, new
  `IdlePort`, `CardWatchPorts`); the web adapters look the globals up on every call so fake timers keep working.
- `state.ts` and `shared.ts` belong to parallel lanes, so their fields stay where they are: `snapshot.ts` passes
  `cardWatchers`/`cardWakeAt` to the core through a small getter/setter clock object.
- The cache store reuses `loadStoredJson`/`saveStoredJson` (`storage.ts`), so an empty or broken value reads as no
  cache, as before.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_part3_slice4f_connection_snapshot_client | Part 3 slice 4F lane | this slice | see PR head (2026-12-09) |

## Verification Proofs
Observed on the slice commit:
- New core tests ran first against missing modules (2 files failed to import), then pass: 36 tests.
- `pnpm --filter @goat2/client test` -> 38 files, 280 tests passed.
- `pnpm --filter @goat2/client typecheck`, `pnpm --filter @goat2/web typecheck`, `pnpm --filter @goat/client-runtime typecheck` -> exit 0.
- `apps/web: vitest run src/host/ src/bot-home/BotHomeAccessRefusal.test.tsx` -> 86 files, 539 tests passed.
- `pnpm check:ratchets` -> exit 0; `host-client-lines` 5796 -> 5545 (-251); `goat2-client-impure-imports` 0 / 0.
- `python3 scripts/v1-lift.py --check` -> 0 problems; `node scripts/check-discipline.ts <merge-base> HEAD` -> 0 findings.

NOT RUN: `coordinatorStream.performance.browser.test.tsx` (browser perf suite; it exercises the pagehide flush through
`window.addEventListener`, which the web adapter keeps).

## Open Gaps
- Mobile does not call the new modules yet; wiring them into the phone client is a follow-up slice.
- The coordinator locks `host-client-lines` in `scripts/ratchets.json` after all parallel slices land.

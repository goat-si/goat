# Part 3 Wave 6C: remaining pure host utilities in @goat2/client

## Goal
Move the platform-agnostic logic of four web host modules into `@goat2/client` so mobile and other clients reuse it,
with web imports unchanged:

| web module | package module | what it holds |
|---|---|---|
| `apps/web/src/host/hostStatus.ts` | `packages/goat2-client/src/hostStatus.ts` | `HostStatusFeed` (one `subscribe_host_status` subscription owned by its watchers), `HostStatus`, `HostStatusEvent` |
| `apps/web/src/host/pullRequestRefreshes.ts` | `packages/goat2-client/src/pullRequestRefreshes.ts` | `PullRequestRefreshesFeedController`, `PullRequestRefreshesFeed` |
| `apps/web/src/host/threadCwd.ts` | `packages/goat2-client/src/threadCwd.ts` | effective / writable thread cwd rules and their reasons |
| `apps/web/src/host/agentCursor.ts` | `packages/goat2-client/src/agentCursor.ts` | browser tab id parsing, desktop CUA cursor detection and primary cursor choice |

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `d57f890b24` (2026-12-09).
- Observed: all four files import only `@goat2/contracts-rs` types or the web `wire.ts` re-exports of
  `ClientFrame`/`HostFrame` (also exported from `@goat2/client` `wire.ts`), so they move without new ports.
- Observed: none of their export names exist in `packages/goat2-client/src/index.ts` today
  (`HostStatusSource`, `HostStatusFeedEvent`, `HostStatusFrame` are different names).
- Out of scope: `apps/web/src/host/client/**`, `packages/client-runtime/**`, `scripts/ratchets.json` (Wave 6A/6B, #4723/#4724/#4731).

## Plan
1. Failing-first tests: `packages/goat2-client/src/{hostStatus,pullRequestRefreshes,threadCwd,agentCursor}.test.ts`
   (fail on missing modules).
2. Move the code verbatim into the package (imports switched to `./wire.ts` / `./hostStatus.ts`).
3. Replace the web files with thin re-export shims over `@goat2/client`, keeping every export name.
4. Export the four modules from `index.ts` in alphabetical position.
5. Check: package tests and typecheck; web and client-runtime typecheck; web `src/host` vitest; ratchets;
   v1-lift check; discipline check.

## Audit
- Codex `gpt-6.1-terra` xhigh plan audit: one P1, the package `wire.ts` imports `ClientFrame`/`HostFrame` without
  re-exporting them. Resolved: the moved `hostStatus.ts` and `pullRequestRefreshes.ts` import both types from
  `@goat2/contracts-rs` directly. No other findings.

## Build
- The four modules moved verbatim apart from those imports; the web files are one-statement re-export shims
  with the same export names, so every existing web import (relative, extensionless and `import()` type references)
  resolves unchanged. `index.ts` exports each module next to its alphabetical neighbour.
- Failing-first: the four new package test files failed with "no tests" (modules missing) before the move.

## Verification (observed 2026-12-09 on this branch)
- `pnpm --filter @goat2/client test`: 59 files, 461 tests passed.
- typecheck `@goat2/client`, `@goat/client-runtime`, `@goat2/web` (tsc + v1): exit 0.
- `apps/web` `vitest run src/host`: 88 files, 554 tests passed.
- `pnpm check:ratchets`: exit 0, `goat2-client-impure-imports 0/0`.
- `python3 scripts/v1-lift.py --check`: 0 problems.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings (at `f83c5f85ad`).

## C-gate review
- Codex `gpt-6.1-terra` xhigh on `f83c5f85ad`: PASS, no P0/P1/P2. Moved code matches the originals apart from the
  type imports; every export is kept; the protected paths are unchanged.
- Open (follow-up, outside this move-only slice): GOAT 1 `packages/client-runtime/src/state/pullRequests.ts:261`
  at `916b5ccc1b2` also keeps a per-linked-thread refresh subscription with a 10-second polling fallback; GOAT 2's
  feed relies on host epochs only.
- NOT RUN: live app checks (no UI or runtime behaviour change).


# Web: manual useMemo/useCallback removal, batch 1

## Goal

Lower the `manual-memo-hooks` ratchet by removing manual `useMemo`/`useCallback` calls from `apps/web/src` files that
React Compiler already compiles, with identical behavior and no new bailouts.

## Baseline & Audit Evidence

Baseline `origin/goat2` `ac62311c2c` (2026-12-09). Observed: `manual-memo-hooks` 169 findings. Filtering out files listed in
`scripts/react-compiler-bailouts.json` and the paths owned by other lanes (`threads`, `agents`, `settings`, `sidebar`, `host`,
`v1`, `artifacts`, `providers`, `onboarding`, `requests`, `auth`, `entities`, `decisions`) left 30 findings in 8 files:
`app/BotChat.tsx` (7), `app/Workspace.tsx` (8), `app/rail.tsx` (1), `fleet/FleetMode.tsx` (1), `fleet/machineActions.tsx` (4),
`identity/machineIdentity.ts` (1), `inbox/InboxBridge.tsx` (4), `ui-state/useNarrowViewport.ts` (4).

Inferred from reading the code, then checked against the compiled output of all 8 files: every removed hook's dependency list covers what it reads (the extra `ui.threadId` in
`app/rail.tsx` was unused), so the compiler's own memoization keys on the same or fewer values; none relied on stale deps.

## Decisions

- 25 of the 30 eligible findings removed. Review (codex / xai/grok-4.7, P1) and the compiled output
  (`oxc-transform-react`, the compiler apps/web ships) showed the compiler leaves five values uncached: `outbox`, `pending` and
  `deliveredResultAt` in `app/BotChat.tsx` and `resolvedRailDestinations`/`railMoreDestinations` in `app/Workspace.tsx`. Each
  flows into a function call past a later hook call, so its scope is pruned; a fresh `pending` would re-run the
  `V1ThreadTimeline` optimistic projection on every BotChat render. Those five keep their manual `useMemo`.
- `app/rail.tsx` reads `ui.mode` and `ui.settingsPath` into locals so the compiled record keys on those fields (the
  whole `ui` object would invalidate it on every ui update).
- Values that fed effects or `useSyncExternalStore` (`useNarrowViewport` subscribe, `InboxBridge` `waiting`) are left to the
  compiler, confirmed by `node scripts/react-compiler-bailouts.ts <files>` printing CLEAN.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_perf_manual_memo_hooks_batch1` | perf manual-memo lane | 8 web files + ratchet | see PR (2026-12-09) |

## Verification Proofs

On the PR head: `pnpm --filter @goat2/web typecheck` exit 0; `pnpm check:ratchets` exit 0 (`manual-memo-hooks` 144/144,
`react-compiler-bailouts` 132/132, unlisted 0); vitest `--maxWorkers=2` on `src/fleet src/identity src/inbox src/ui-state
src/app` plus the `bot-home/BotChat*` tests: 34 files, 234 tests passed; `python3 scripts/v1-lift.py --check` 0 problems;
`node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

NOT RUN: browser-mode vitest (`*.browser.test.tsx`), Playwright e2e.

## Open Gaps

- 144 findings remain, mostly in bailout-listed files or other lanes' paths; they need those functions to compile first.

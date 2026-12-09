# 2026-12-10 React Compiler memo hygiene (Part 3)

Branch `goat/21ce386b`, based on `goat2` f521c5a696.

## Scope and count

`manual-memo-hooks` measured 74 on the base, but 57 of those sit in `apps/web/src/v1/` (the open v1-lift lane) and
none in `apps/web/src/host/`, so 17 were in scope. This wave removes 5 and keeps 12; the ceiling in
`scripts/ratchets.json` goes from 74 to 69. No other ceiling moved (`react-effect-hooks` stays 164).

## What changed

Removed, each checked against the compiled output (`oxc-transform-react`, the compiler apps/web ships) and its
consumers:

- `apps/web/src/app/Workspace.tsx`: `resolvedRailDestinations` and `railMoreDestinations`. The
  `useRailDestinationMeta` call moved above them (no hook in between, so hook order is unchanged); before, the arrays
  were built across that hook and the compiler could not cache them. They now sit in the rail's cache block, and their
  one consumer (`RailMorePopover` `destinations`) only reads them during render.
- `apps/web/src/settings/memory/useMemoryDreamReview.ts` `resolve`, `apps/web/src/threads/ThreadMode.tsx` `openAgent`,
  `apps/web/src/threads/useManualCompaction.ts` `onCompact`: used only in click handlers, inline closures and
  truthiness checks; the compiler caches each with the same inputs the old deps listed.

Kept, with the reason (comments added where the file had none):

- Effect dependencies: `DevicesSection` `cancelInvite`, `useMemoryDreamReview` `reload`, `agentsPanel` `loadDetail`
  and `load` (`AgentDetail` load effect). The compiler caches them in the product, but the plain `unit` Vitest project
  runs without the compiler, where a new identity cancels the shown QR, resubscribes to memory status or reloads agent
  activity.
- Values the compiler leaves uncached: `BotChat` and `ThreadColumn` `outbox`/`pending` (they reach unknown calls past
  later hooks) and `BotChat` `deliveredResultAt` (a full scan of the lines returning a string; primitives are not cached).
- `providers/Catalog.tsx` `items`: `catalog()` reads the locale through the global `webT`, so `locale` is a hidden input.
- `PressureHoldBanner` and `useSidebarCards`: they create stateful external stores for `useSyncExternalStore`.

No counted effect in the touched files is plain derived state (they are subscriptions, timers, listeners and history
recovery), so none was removed.

## Verification (Node 26.12.1)

- apps/web `vitest run --project unit --project unit-compiled`: 939 files, 6564 passed, 1 skipped, 0 failed.
- `pnpm -r typecheck`, `pnpm check:i18n`, `python3 scripts/v1-lift.py --check` (0 problems),
  `node scripts/check-discipline.ts origin/goat2 HEAD`: pass.
- `pnpm check:ratchets`: manual-memo-hooks 69 / 69, react-effect-hooks 164 / 164, react-compiler-bailouts 0 / 0,
  react-compiler-unlisted-bailouts 0 / 0. `node scripts/react-compiler-bailouts.ts` on the touched files: CLEAN.
- The compiled side is shown by the compiler output (each removed value lands in a cache block guarded by the old deps
  or a superset), since none of the affected tests is in the `unit-compiled` project's list.

NOT RUN: a manual pass in the running app (no visible change is expected).

## Review

Codex gpt-6.1-terra xhigh (A-Gate + C-Gate). Round 1 CHANGES with one P1: without the compiler, `cancelInvite` got a
new identity on each render, so its unmount effect cancelled the shown QR (10 settings tests failed in the plain `unit`
project; the memory dream review test also timed out). Taken: every removed callback that reaches an effect dependency
is back to `useCallback`, and the count went from 65 to 69. Round 2 PASS with no P0/P1; its P2 (no compiled unit test
covers these files) is noted above.

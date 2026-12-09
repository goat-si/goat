# Web useRenderPhase burn-down outside v1 (React Compiler hygiene, part 3)

## Goal
Fewer `useRenderPhase(...)` escape hatches (apps/web/src/lib/renderPhase.ts) in apps/web production code, with no
behavior change under plain or React-Compiler-compiled code. Scope: outside apps/web/src/v1/ (the v1-lift lane owns
it) and outside the files of open PR #5000 (Workspace rail, useMemoryDreamReview, ThreadMode, useManualCompaction).
scripts/ratchets.json stays untouched so the coordinator ratchets the count after landing.

## Baseline & Audit Evidence
- Baseline origin/goat2 `90f815bf78` (2026-12-10). `pnpm check:ratchets` (observed): use-render-phase-calls 49 / 49.
- `rg 'useRenderPhase\(' apps/web/src -g '!*.test.*'` (observed): 46 of the 49 calls are under apps/web/src/v1/;
  only three are in scope: apps/web/src/threads/useSidebarCards.ts (2) and apps/web/src/host/steerHandoff.ts (1).

## Decisions
- useSidebarCards: the previous committed inputs (a ref compared in render, written in a layout effect) move into the
  per-instance sidebar cards store. The store exposes `snapshotFor(inputs)`, used as the `useSyncExternalStore`
  snapshot (React calls it on every render and the compiler never caches a hook call), and `commitInputs(inputs)`,
  called from the layout effect; it flushes when the inputs changed and the page is visible, as `commitProps` did.
  A fresh store (first mount or a new client) treats its first render as unchanged. Both calls are gone.
- steerHandoff: kept. A steer's first-seen time is the clock at the render that first draws it, so it can go straight
  to the timeline; an effect would draw it in the queue banner for one commit, and a bare `Date.now()` in the body would
  be cached by the compiler. Its comment now says so.
- useSidebarCards.test.tsx joins the unit-compiled Vitest project, so the compiled hook runs the same render-count,
  suspended-render and folded-key tests.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_render-phase-burndown | React Compiler hygiene part 3 | useSidebarCards, steerHandoff comment, vitest list | see PR (2026-12-10) |

## Verification Proofs
- `pnpm check:ratchets` on the branch: use-render-phase-calls 47 / 49 (LOWERABLE), react-compiler-bailouts 0 / 0,
  react-compiler-unlisted-bailouts 0 / 0.
- apps/web `vitest run --project unit --project unit-compiled`: all files pass (counts in the PR).
- `pnpm -r typecheck`, `pnpm check:i18n`, `python3 scripts/v1-lift.py --check`, `scripts/check-discipline.ts`: pass (PR).

## Open Gaps
- The remaining 46 calls sit under apps/web/src/v1/ and wait for the v1-lift lane.
- scripts/ratchets.json max for use-render-phase-calls is still 49; lower it to 47 after this lands.

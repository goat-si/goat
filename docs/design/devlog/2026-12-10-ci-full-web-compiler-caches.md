# ci:full Web failures after #5046: lost compiler caches on the timeline and pinned sidebar rows

## Goal
The Web & Desktop and Web browser (Chromium) jobs of ci:full run 48557002673 on origin/goat2 pass again, with the
render regressions fixed in production code: render budgets, assertions and scripts/ratchets.json unchanged.

## Baseline & Audit Evidence
- Baseline origin/goat2 `3abf8a83db` (2026-12-10). Reported failures (ci:full run 48557002673): StorageSettingsPage
  heading lists; subagentsScale.browser.test.tsx timeline renders 5 (<= 2) and 28 (<= 8 while typing 20 keys);
  threadsScreenRenders.browser.test.tsx "running card change" with origin `SortableThreadRow: context`.
- Observed on the baseline (local Chromium headless shell): the same three Chromium failures with the same numbers, and
  4 failing StorageSettingsPage tests (unit and unit-compiled).
- StorageSettingsPage.test.tsx: #5079 (`3b438ace71`) renders the Worktree agent rules card after the worktree sections
  (apps/web/src/v1/seam/goat2/StorageSettingsScreen.tsx:334 @ `3abf8a83db`) and updated storageSettings.test.tsx, not
  this second heading list. Test-only.
- subagentsScale: render causes (reactRenderCounter with the timeline components watched) show every ThreadColumn
  render (the agents store on each publish, the draft store on each key) reaching V1ThreadTimelineBody with a new
  `pending`; stableTimelineProps.ts already absorbs the callbacks and compares `history` by fields.
- threadsScreenRenders: every SortableThreadRow re-renders through dnd-kit's SortableContext value.
- Root cause (observed with oxc-transform-react, the compiler apps/web ships): #5046 (`1e082b915c`, memo burndown
  47 -> 37) removed the useMemo around ThreadColumn's `outbox`/`pending` and ThreadSidebarList's
  `pinnedSortable`/`pinnedCollision`, expecting React Compiler to cache them. Before #5046 the compiled
  ThreadSidebarList guards `pinnedSortable` on `pinnedSortableKeys`; from #5046 on both files compute these values raw
  on every render. Each array reached plain function calls after later hooks, so the compiler pruned their scopes. The
  listed suspects #5059, #5070, #5074, #5076, #5079 and #5080 do not change these values.
- Proof: reverse-applying only #5046's hunks for those two files on the baseline makes both Chromium files pass (12/12).
- Audit of #5046's other removed memos (compiled output): `threadRef` in V1ChangesSurface and V1ThreadTimeline,
  sideChatPort `key` and the entities.ts shell list are cached. DeveloperSettingsScreen `providerSummary` (renders
  counts only) and ThreadFind `matches` are not cached (see Open Gaps).

## Decisions
- Fix the production identity loss with React Compiler-friendly hooks, no manual memo (manual-memo-hooks stays 37, memo
  directives stay 0): apps/web/src/threads/thread-mode/useThreadPendingTimeline.ts (steer handoff, filtered outbox,
  active-outbox flag, pending bubbles) and apps/web/src/v1/seam/goat2/sidebar/usePinnedRowsDnd.ts (pointer sensors,
  sortable ids, collision function).
- The compiler (infer mode) compiles a `use*` function only when it calls a hook, so each hook takes the hook call that
  belongs with its values: useSteerHandoff (steers feed `pending`) and useSensors/useSensor (the other dnd-kit input
  that must keep its identity). A derive-only hook was left uncompiled (observed) and would not have fixed anything.
- StorageSettingsPage.test.tsx expects the card where #5079 put it.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_overnight-clean-ci-web-perf | overnight clean CI web perf lane | the fixes above | see PR (2026-12-10) |

## Verification Proofs
All observed on the branch (fix commit `196eb11a06` plus the comment and devlog commit after it), Linux, Chromium
headless shell 1255.
- The two perf files: 12/12 pass (baseline 9/12). Thread view timeline renders 5 -> 0 (budget <= 2); typing 20 keys
  28 -> 2 (budget <= 8); running card change 1 commit, 65 -> 55 renders, origins only ThreadSidebarCards (baseline
  added SortableThreadRow through its context).
- `pnpm --filter @goat2/web test:browser`: 158 files, 836 tests passed. `pnpm --filter @goat2/web test:browser-perf`:
  9 files passed, 1 skipped (28 passed, 2 skipped: the heap soaks behind their minutes switch).
- `pnpm --filter @goat2/web test` (unit + unit-compiled): 1012 files, 7128 passed, 1 skipped. StorageSettingsPage.test.tsx
  and storageSettings.test.tsx in unit and unit-compiled: 26/26.
- `pnpm -r typecheck`: exit 0. `pnpm check:ratchets`: exit 0, ceilings unchanged (react-effect-hooks 141/141,
  manual-memo-hooks 37/37, manual-memo-directives 0/0, use-render-phase-calls 35/35, v1-seam-pkg-v1-imports 201/201,
  react-compiler-bailouts 0/0). `pnpm check:i18n`, `python3 scripts/v1-lift.py --check`,
  `node scripts/check-discipline.ts origin/goat2 HEAD`: pass.
- `node scripts/react-compiler-bailouts.ts` on ThreadColumn, ThreadSidebarList and both hooks: CLEAN; their compiled
  output guards `outbox`/`pending` on their inputs and `pinnedSortable`/`pinnedCollision` on the keys string.
- Review: Codex gpt-6.1-terra xhigh, round 1 APPROVE, no P0/P1; its P3 (the onFinishDrag comment) is fixed.
- NOT RUN: ci:full on the PR head (the full suite is dispatched on the goat2 tip after landing, per the CI policy);
  macOS and Windows browser runs.

## Open Gaps
- P2: ThreadFind `matches` (apps/web/src/v1/seam/goat2/timeline/ThreadFind.tsx:57 @ `3abf8a83db`) has been recomputed on
  every ThreadFind render since #5046, which costs time only while Find is open with a query. Left for the v1/seam owner
  so this lane stays off cc-01's seam import migration.
- Process: a memo burndown that relies on "the compiler caches it" should check the compiled output (oxc-transform-react)
  or a render-count test; the Chromium budgets that caught this run only in ci:full.

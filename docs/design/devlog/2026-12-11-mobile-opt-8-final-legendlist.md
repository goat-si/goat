# Mobile-Opt-8: the last FlatLists move to LegendList

## Goal

Every production list in `apps/mobile/src` renders through LegendList (`@legendapp/list/react-native`
3.3.5), which mounts only the rows near the screen and reuses their containers while scrolling. A
static guard keeps a FlatList from coming back.

## Baseline & Audit Evidence

Baseline `44c82674a9` (`goat2`, 2026-12-11). The brief named six surfaces; the new guard
(`apps/mobile/src/legendListGuard.test.ts`) found eight production files on the baseline:

- `features/goat-bot/MobileBotWork.tsx` (Bot Home), `features/settings/SettingsMemoryRouteScreen.tsx`
  (two lists), `features/pull-requests/PullRequestFilterSearchScreen.tsx`,
  `PullRequestLabelsScreen.tsx`, `PullRequestReviewersScreen.tsx`,
  `features/review/ReviewCommentComposerSheet.tsx` (the six in the brief);
- `features/media-gen/MobileMediaStudioScreen.tsx` and `features/threads/ThreadArrangementSheet.tsx`,
  which the zero-FlatList guard also covers, so they are in scope.

LegendList 3.3.5 facts this work relies on (read in `apps/mobile/node_modules/@legendapp/list/react-native.mjs`):
with `recycleItems` a container keeps its component instance for the next item (without it the
item subtree is keyed and remounts); a container re-renders on item key, item data or `extraData`;
`scrollToIndex` never fails, scrolls to an estimated offset and pins the render range around the
target; `scrollTo` clamps offsets at `-contentInsetStartAdjustment`; the default scroll component is
`Animated.ScrollView`, so `stickyHeaderIndices` works without a custom one; `alwaysRender.keys` keeps
chosen items mounted.

## Decisions

- **Bot Home moves into its own module.** `MobileBotHomeList.tsx` holds the LegendList, a memo entry
  row and a module-level `renderItem`; `MobileBotWork.tsx` drops from 1,022 to 945 lines, so the
  `mobile-file-lines-over-1000` ratchet is lowered from 27 to 26. `testID="goat-bot-home-scroll"`,
  the sticky tab row (index 1), keyboard insets and the peek cover are unchanged. No
  `NativeScrollView`: the list lives in a page-sheet modal with no native header.
- **Home's scroll re-aims instead of retrying failures.** LegendList has no `onScrollToIndexFailed`.
  `mobileBotHomeScroll.ts` finds the target by key on every attempt, scrolls (animated the first time),
  then every 100 ms aims again without animation until the entry is measured and holds its place,
  at most three more times. A new scroll, a drag (`onScrollBeginDrag`), closing the sheet or unmount
  cancels it. The routine row still refines the landing through `onFocusedRowLayout`.
- **Recycling safety on Home.** Rows build from closures the sheet rebuilds each render, so a
  rebuilt entry re-renders its row (as before); drafts, wordings and expanded work already live in
  the sheet. The one row state tied to an item, a task summary's Show more, is now keyed by the
  task card's key (`GoatBotTaskRow.tsx`), so a recycled row does not open another task's summary
  (review round 1, P2: keying by the summary text leaked between tasks with the same summary).
- **PR pickers.** Filter Search and Labels register with the native header on iOS
  (`NativeScrollView`, as Reviewers already did through its own marker); memo `SelectionRow` rows,
  56 pt estimate, selection and pending state in `extraData`. Reviewers keeps its marker scroll view
  and sets `contentInsetStartAdjustment` so the reset to `-insets.top` is not clamped to 0.
- **Review comment preview.** `getFixedItemSize` = `codeSurface.rowHeight` with the list keyed by the
  row height (fixed sizes are cached per key); rows are absolutely positioned, so the list gets an
  explicit width from `sourceLineListWidth` (font size x system font scale), capped at 32,000 px
  like the native source view.
- **Memory.** Both lists register with the native header on iOS like every other Settings page;
  the memory row moved to `MemoryListRow.tsx` (the screen shrinks, still over 1,000 lines as on
  the baseline). Recycling is on: entry rows follow the environment they are given, selection rows
  are keyed by memory and the batch keeps what is checked (passed through `extraData`).
- **Thread arrangement keeps `recycleItems={false}`.** Each row animates its drag gap with
  Reanimated; a recycled row would glide a new thread from the previous thread's offset during
  auto-scroll. Sizes are fixed per row (list keyed by row and header height), and the dragged row
  stays mounted with `alwaysRender` so its pan gesture survives a long auto-scroll.
- **Media Studio** keeps its one gallery entry (LegendList 3.3.5 has no masonry layout) with paging
  and pull to refresh; `extraData` re-renders it as the library, the clock and picking change.
- **Tests.** Bot Home suites share `mobileBotHomeListTestHarness.tsx`; the events test's list
  reports measured entries through `getState`. The failed-scroll test was removed with the API it
  simulated; `mobileBotHomeScroll.test.ts` covers re-aiming, the retry bound, key lookup and
  cancellation. `memoryNativeHarness.tsx` mocks the list package for its importers, including the
  thread feed's `useViewabilityAmount`, because its mock replaces theirs.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_mobile-opt-8-final-legendlist` | Mobile-Opt-8 lead | the eight files above, their tests, guard | see PR (2026-12-11) |

## Verification Proofs

RED first: on the baseline, `pnpm exec vp test run --project unit src/legendListGuard.test.ts`
(from `apps/mobile`) failed listing the eight files; after the change it passes. The parsing
guard's detection, run over `git archive 44c82674a9 apps/mobile/src`, lists the same eight files
and lines (for example `features/goat-bot/MobileBotWork.tsx:21,295,939`) and none on the head.

Review round 1 (Codex `gpt-6.1-terra`, high) on `d62bb512ed`: PASS, no P0/P1; two P2s fixed in the
next commit (guard parsing, summary state keyed by task). The two Bot Home details tests that wait
for a re-aim run the 100 ms clock with fake timers. After the fixes: mobile `tsc --noEmit` exit 0;
unit `src/legendListGuard.test.ts src/reactCompilerCoverage.test.ts src/features/goat-bot/` 50 files,
2,086 tests passed; react `src/features/goat-bot/` 89 files, 946 tests passed.

On the working tree before commit, from `apps/mobile` unless noted:

- `pnpm exec tsc --noEmit` exit 0.
- `pnpm exec vp test run --project unit src/legendListGuard.test.ts src/reactCompilerCoverage.test.ts src/hermesRuntimeSafety.test.ts src/freezeGuard.test.ts src/startupModuleGraph.test.ts src/features/goat-bot/mobileBotHomeScroll.test.ts src/features/media-gen/ src/features/files/`
  -> 24 files, 1,900 tests passed (guard GREEN, compiler coverage with no bailouts in the new files).
- `pnpm exec vp test run --project react src/features/settings/ src/features/threads/ src/features/goat-bot/ src/features/browser/ src/features/pull-requests/ src/features/review/ src/features/media-gen/`
  -> 194 files, 1,654 tests passed. An earlier run caught the harness's list mock replacing the thread
  feed suites' own (11 failures, `useViewabilityAmount` missing); fixed in `memoryNativeHarness.tsx`.
- `pnpm test` (unit + react) -> 946 of 947 files, 8,751 tests passed; `hermesRuntimeSafety.test.ts`
  timed out at 120 s under the full parallel run and passed alone (4/4, 37 s).
- Repository root: `pnpm -r typecheck` exit 0; `pnpm check:ratchets` exit 0 (`mobile-file-lines-over-1000`
  26 / 26 after lowering); `pnpm check:parity` 0 findings; `pnpm check:i18n` 0 new; `python3 scripts/v1-lift.py --check`
  0 problems; `node scripts/check-discipline.ts` 0 findings.

NOT RUN: iOS Simulator boot and screenshots of the changed screens (TS-only lane machine; a
maintainer boots the head per AGENTS.md section 8). NOT RUN: Android emulator checks of drag
reordering and of the Memory and PR picker insets. NOT RUN: on-device scroll profiling.

## Open Gaps

1. Simulator evidence for the PR head (`missing_mobile_simulator_screenshot` until uploaded): Bot
   Home with a routine focus, Memory list, the PR label picker and the review comment preview.
2. Device check of a long drag with auto-scroll in Arrange threads.
- **The guard parses.** `legendListGuard.test.ts` parses each production file that mentions FlatList
  with Babel (TypeScript, plus JSX for .tsx/.jsx) and reports `Identifier`/`JSXIdentifier` nodes named
  FlatList, so comments and strings never count (review round 1, P2: the first version stripped
  comments with a regex that a `/*` inside a string could fool). Its fixture covers both.

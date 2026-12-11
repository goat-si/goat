# Mobile-Opt-6: LegendList recycling, memoized rows and a lazy source WebView

## Goal

Long files, CSV/TSV previews and the review, command palette and history search lists on the phone
mount only the rows on screen and reuse them while scrolling. Moving a highlight or selection
re-renders only the rows that change. iOS and line-list source views never evaluate
`react-native-webview`.

## Baseline & Audit Evidence

Baseline `1df34f41d4` (`goat2`, 2026-12-11). Observed by reading code at that commit:

- `apps/mobile/src/features/files/SourceFileSurface.tsx` rendered lines in an unrecycled `FlatList`
  (`initialNumToRender={80}`, `maxToRenderPerBatch={80}`, `windowSize={12}`), built a new long-press
  closure per row on every render, and imported `WebView` statically even though only Android's
  selectable mode renders it.
- `apps/mobile/src/features/files/DelimitedFilePreview.tsx` mounted every captured cell at once
  (up to 100 rows x 30 columns = 3,000 cell views).
- `ReviewSheet.tsx`, `CommandPalette.tsx` and `HistorySearchSheet.tsx` used `FlatList` with
  per-row closures.
- LegendList 3.3.5 (`apps/mobile/node_modules/@legendapp/list/react-native.mjs`): a container
  re-renders its row only when `[itemKey, data, extraData]` change; `getFixedItemSize` results are
  cached per item key in `sizesKnown` and only cleared by `clearCaches` or a column change;
  `scrollToIndex` clamps the index, never fails and resolves a promise; rows are positioned
  absolutely, so they do not give the list a width.

## Decisions

- **Line jumps re-aim on measured positions.** LegendList has no `onScrollToIndexFailed`, so
  `createSourceLineScroll` reads `getState().sizeAtIndex/positionAtIndex` and re-aims every 100 ms
  until the target row is measured and holds its position, at most 5 retries. Cancel on drag,
  unmount and file swap is unchanged. The brief's `scrollToOffset` fallback is gone: it only served
  the failure callback LegendList does not have.
- **Explicit widths inside horizontal scroll views.** The unwrapped source list takes
  `sourceLineListWidth` (longest line in monospace columns, tabs as 4, wide characters as 2, at
  least the window, at most the native view's 32,000 px). The table takes columns x 192 px (the
  cell's `w-48`), and its truncation notice keeps the visible width.
- **`key={path:rowHeight}` on the source list**, because fixed sizes are cached per line index and a
  new file or code font size must start fresh. The jump effect depends on the row height too, so the
  remounted list scrolls back to the target line (review round 1, P2; regression test added).
- **Width follows the system text size**: `sourceLineListWidth` gets the code font size times
  `useWindowDimensions().fontScale` (review round 1, P2). The 32,000 px cap stays, matching the
  native source view; lines past it end in an ellipsis, and wrap mode shows them in full.
- **Row callbacks are stable through React Compiler.** Review round 1 (P2) read `selectResult`,
  `openHit` and `handleSelectFile` as new on every render. The Metro-flag compile of
  `CommandPalette.tsx` caches `selectResult` on `[close, runResult]` and `runResult` on
  `[contentMatchByKey, query, threads, visitThread]`; neither depends on the selection, so moving it
  re-renders only the two rows whose `selected` flips. No change.
- **`NativeScrollView` only when the source view owns the screen's header** (iOS, not embedded), so the
  composer context sheet does not register its list with a header it does not own.
- **The palette's sizes are measured.** The "In messages" row is taller, and the label moves between
  keys, so `getFixedItemSize` would keep a stale size; `getItemType` puts that row in its own pool.
- **Review file row estimate 52 px** (`min-h-12` plus `mt-1`) instead of the brief's 48, so the
  estimate matches the smallest real row.
- **Lazy WebView test split.** `vi.mock` does not intercept a module-local `require` (probe: the real
  package was loaded and failed with `ERR_MODULE_NOT_FOUND`), so the iOS render test proves no load
  happens (a static import trips the mock factory, a reached `require` would throw), and a source
  check plus `hermesRuntimeSafety.test.ts` cover the Android `require` staying in Metro's graph.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_mobile-opt-6-legendlist` | Mobile-Opt-6 lead | the six files above and their tests | `e194a32b67` implementation, `5d1a6f39b0` review round 1 fixes (2026-12-11) |

## Verification Proofs

On `e194a32b67`, then `5d1a6f39b0` for the review fixes, from `apps/mobile` unless noted:

- RED first, on the baseline component with the new test: `pnpm exec vp test run --project unit
  src/features/files/SourceFileSurface.test.tsx` -> 4 failed (WebView loaded once on iOS; no
  LegendList; all 40 rows re-rendered when the target line moved). After the change: 4 passed.
- RED first: `DelimitedFilePreview.test.tsx` -> 2 failed (3,000 cells mounted; no table width), 1
  guard passed. After: 3 passed.
- Review round 1 (Codex `gpt-6.1-terra`, high): no P0/P1; three P2s, handled in Decisions. RED first:
  the new jump-after-font-change test failed at its post-remount assertion (`expected [] to deeply
  equal [ 29 ]`); on `5d1a6f39b0` `SourceFileSurface.test.tsx` passes 5/5.
- Rerun on `69fc61085a` (code identical to `5d1a6f39b0`): files and `freezeGuard` unit tests pass;
  react project files and conversation-find 8 files, 36 tests passed; compiler coverage 8 passed;
  `pnpm -r typecheck` exit 0; parity 0 findings; i18n 0 problems; v1-lift 0 problems; discipline 0
  findings. `hermesRuntimeSafety.test.ts` failed once while `pnpm -r typecheck` ran beside it on the
  same machine (failure text not captured) and passed 4/4 in 17 s when rerun alone on the same head.
- `pnpm exec vp test run --project unit src/hermesRuntimeSafety.test.ts src/freezeGuard.test.ts
  src/features/files/` -> 13 files, 49 tests passed.
- `pnpm exec vp test run --project react src/features/files/ src/features/conversation-find/` -> 8
  files, 36 tests passed (includes `FileSourceSurface.test.tsx`, `HistorySearchSheet.test.tsx`).
- `pnpm exec vp test run --project unit src/reactCompilerCoverage.test.ts -t '<the six files>|Metro'`
  -> 8 passed, no compiler bailouts.
- Repository root: `pnpm -r typecheck` exit 0; `pnpm check:ratchets` exit 0; `pnpm check:parity` 0
  findings; `pnpm check:i18n` 0 problems; `python3 scripts/v1-lift.py --check` 0 problems;
  `node scripts/check-discipline.ts` 0 findings.

NOT RUN: iOS Simulator boot and screenshot of the changed screens (this lane machine is TS-only and
does not run the mobile build; a maintainer boots the head per AGENTS.md section 8 before merge).
NOT RUN: Android emulator check of selectable source mode (the lazy WebView path) and of long-press
line selection. NOT RUN: on-device scroll profiling of long files.

## Open Gaps

1. Simulator evidence for the PR head (`missing_mobile_simulator_screenshot` until uploaded): boot
   `GOAT Dev iPhone` with a paired scratch host, open a long source file, a CSV preview, the review
   file list and the command palette, and upload with `scripts/pr-evidence-upload.sh`.
2. Android: confirm selectable source mode still renders the WebView and long-press opens it.

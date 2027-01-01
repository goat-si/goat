# Wave 2 Batch 2 Web UX Craft: Terminal shortcuts/batch close, ThreadFind Escape, Timeline & Right-Panel persistence

Lane: R2-4 L2 (`w2-ux-timeline-diff-terminal`). Base: `origin/goat2` (`09b7e177170650a35a626424f0e94199fb94734f`).

## Problems

1. **#8 Terminal eats `F6` / workspace chords & batch close silently kills live PTYs**
   - `apps/web/src/components/ThreadTerminalDrawer.tsx`: `handleBeforeKey` only yielded 7 hardcoded chords, so Ghostty encoded `F6` / `Shift+F6` / `Mod+F6` (injecting `~` into the shell) and ate other `terminalFocus`-active workspace/right-panel shortcuts.
   - `apps/web/src/terminal/terminalSurfaceClose.ts`: `closeOtherSurfaces`, `closeSurfacesToRight`, `closeAllSurfaces`, and `closeListed` (`closeMany`) skipped `confirmTerminalClose`, silently killing running PTYs.
2. **#9a `ThreadFind` Escape hijack**
   - `apps/web/src/timeline/ThreadFind.tsx`: capture-phase `window` Escape listener exempted only dialogs/menus/popups, hijacking Escape pressed inside terminals (Vim / TUI), file/code/markdown editors (including Pierre Shadow DOM `diffs-container`), and diff/PR inline comment annotations.
3. **#11 Timeline drag-selection fight & Right-Panel state wipes**
   - `apps/web/src/components/chat/timelineViewport.ts` & `apps/web/src/components/chat/MessagesTimeline.tsx`: live-follow (`maintainScrollAtEnd` / `useTimelineEndPin`) kept scrolling to the bottom while the user dragged to select text during streaming.
   - `apps/web/src/files/filesBrowseRoot.ts` & `apps/web/src/files/V1FilesSurface.tsx`: `selected` file lived in component `useState`, wiping on every right-panel tab switch / unmount-remount.
   - `apps/web/src/forge/V1PullRequestDetailSurface.tsx` & `apps/web/src/components/pullRequest/PullRequestCodeTab.tsx`: switching `Code` -> `Summary` / `Timeline` unmounted `V1PullRequestCode`, and `PullRequestCodeTab` lacked `useCodeViewScrollRestore` and per-scope fold/whitespace persistence.
   - `apps/web/src/components/DiffPanel.tsx`: clicking a diff header after dragging to select text had no `isSelectionClick` guard, accidentally opening/collapsing the file.
   - `apps/web/src/components/chat/TimelineWorkEntryRow.tsx`, `apps/web/src/components/chat/TimelineV2EventRow.tsx`, and `apps/web/src/components/chat/FileChangeInlineDiff.tsx`: standalone work rows and error `<details>` disclosures did not share `workGroupViewState`, and inline diff load failures rendered plain text without a Retry action.

## Decisions

- **#8a (`ThreadTerminalDrawer.tsx`)**: Added exported `shouldYieldTerminalKeyEvent` resolving once via `resolveShortcutCommand` against the `inTerminal`-active workspace/panel/terminal command set (`workspace.focusNext`, `workspace.focusPrevious`, `rightPanel.toggle`, `rightPanel.toggleMaximized`, `preview.toggle`, `view.reopenClosed`, `terminal.*`, `thread.*`, `rail.jump.*`, `commandPalette.toggle`), preserving `!event.ctrlKey` for `sidebar.toggle` (tmux `Ctrl+B`), `editor.openFavorite` (`Ctrl+O`), `Cmd+\`, and `Cmd+Option+\`, while keeping `Ctrl+C`, `Escape`, and plain PTY input inside Ghostty.
- **#8b (`terminalSurfaceClose.ts`)**: `closeMany` collects non-exited (`live !== false`) terminal labels across closing terminal tabs and awaits `confirmTerminalClose`; already-exited terminals close without prompting. If a new tab opens while confirmation is pending, only the confirmed snapshot IDs are closed so newly opened tabs are never silently dropped or leaked. `finishClose` only releases terminals actually removed from the store.
- **#9a (`ThreadFind.tsx`)**: Added exported `shouldThreadFindIgnoreEscape` combining `escapeOwnedAbove`, `composedPath()` Shadow DOM checks (`diffs-container` `[data-content]`), terminal selectors, non-composer editors (`.ProseMirror:not([data-goat2-composer-editor="true"]):not(.composer-tiptap)`, `.cm-editor`, `.monaco-editor`, `[data-file-markdown-wysiwyg]`), and diff comment annotations (`[data-diff-comment-annotation]`), while ensuring Escape inside `[data-thread-find-bar]` or the main composer still closes Find (preventing fallthrough to Tier-8 `stop_turn`).
- **#11a (`timelineViewport.ts`, `MessagesTimeline.tsx`)**: Added `hasActiveTimelineSelection` and `isSelectionActive` / `onSelectionActiveChange` on `TimelineViewport` (tracking primary pointer drags >= 3px and non-collapsed selections inside `scrollNode`, ignoring bare 0px clicks). Wired `timelineSelectionActive` into `endMaintenance` (disabling both `maintainScrollAtEnd` and `useTimelineEndPin`) and `shouldPreserveReadingPosition` while selection is active.
- **#11b (`filesBrowseRoot.ts`, `V1FilesSurface.tsx`)**: Added a bounded LRU `useSyncExternalStore` per-surface selection store scoped per `HostClient` via `WeakMap<object, Map<...>>` (`useFilesSurfaceSelectionEntry`, pure `resolveFilesSurfaceSelection`, `setFilesSurfaceSelection`) with `lastHandledRevealKey` tracking so tab switches restore the user's pick within a `HostClient` session without stale `initialPath` overwriting later selections, with zero render-time mutations, and without leaking selections across distinct `HostClient` instances (fixing Train #8 Stage 2 browser regression in `V1FilesSurface.browser.test.tsx`).
- **#11c (`V1PullRequestDetailSurface.tsx`, `PullRequestCodeTab.tsx`)**: Kept `V1PullRequestCode` mounted off-flow (`pointer-events-none invisible absolute inset-0` + `aria-hidden` + `inert`, preserving lazy mount until first `Code` visit and avoiding `display: none` scroll reset). Wired `useCodeViewScrollRestore` (with zero-height `onScroll` guard) and a bounded LRU `useSyncExternalStore` store for per-scope `ignoreWhitespace`, `foldOverride`, and `foldChoices`.
- **#11d (`DiffPanel.tsx`, `PullRequestCodeTab.tsx`)**: Exported `isDiffHeaderSelectionClick` wrapping `isSelectionClick` with Shadow DOM selection support (`ShadowRoot.getSelection` and host traversal) and guarded diff header `onClickCapture` in both `DiffPanel` and `PullRequestCodeTab`.
- **#11e (`TimelineWorkEntryRow.tsx`, `TimelineV2EventRow.tsx`, `FileChangeInlineDiff.tsx`)**: Shared `ctx.workGroupViewState.expandedEntries` for standalone `WorkEntryLogRow` rows, error log `<details>`, and `V2ErrorEventDisclosure` (keeping `TimelineWorkEntryRow.tsx` at 997 lines <= 1000L). Added an accessible `role="alert"` error row with Retry (`status.action.retry`, refreshing `useTurnItemDetail` if needed and bumping `retryNonce`) and Open Diff actions in `FileChangeInlineDiff`.

## Verification

- RED -> GREEN Vitest proof across 15 test files (60 tests passing), including:
  - `apps/web/src/components/ThreadTerminalDrawer.test.ts`
  - `apps/web/src/terminal/terminalSurfaceClose.test.ts`
  - `apps/web/src/browser/hostBrowserTabClose.test.ts`
  - `apps/web/src/timeline/ThreadFindEscape.test.tsx`
  - `apps/web/src/timeline/ThreadFindIme.test.tsx`
  - `apps/web/src/timeline/ThreadFind.test.ts`
  - `apps/web/src/components/chat/timelineViewport.selection.test.ts`
  - `apps/web/src/timeline/useTimelineFollow.test.tsx`
  - `apps/web/src/files/filesBrowseRoot.test.ts`
  - `apps/web/src/files/V1FilesSurface.selectionPersistence.test.tsx`
  - `apps/web/src/forge/V1PullRequestDetailSurface.test.tsx`
  - `apps/web/src/forge/V1PullRequestDetailSurface.codePersistence.test.tsx`
  - `apps/web/src/components/pullRequest/PullRequestCodeTab.persistence.test.tsx`
  - `apps/web/src/components/DiffPanel.headerSelection.test.ts`
  - `apps/web/src/components/chat/timelineWorkRowPersistence.test.tsx`
- React Compiler compiled suite (`--project unit-compiled` across 6 affected files, 50 tests): PASS.
- `node scripts/react-compiler-bailouts.ts` (all 13 changed production files): `CLEAN` (0 bailouts).
- `pnpm -r typecheck`: PASS across all 20 workspace packages.
- `pnpm check:parity`: PASS (0 findings).
- `pnpm check:ratchets`: PASS (`file-lines-over-1000: 0/0`, `ts-unreached-modules: 450/450`, `react-effect-hooks: 101/101`, `recessed-precision-web-invariants: 0/0`).
- `pnpm check:i18n`: PASS (0 missing keys, 0 hardcoded UI text).
- `pnpm check:frontend --changed origin/goat2`: PASS (0 violations).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: run on final commit (0 findings).
- Prototype UI visual verification (1440x900 Light & Dark PNGs, 0 console errors): PASS.
- Browser tests in Chromium (`vitest run --project browser`): 9 affected suites (91 tests) PASS — `V1FilesSurface.browser.test.tsx` (25/25, including `toggles the file tree on Mod+\`), `FilesRootSwitcher.browser.test.tsx`, `Code.browser.test.tsx`, `CodeParity.browser.test.tsx`, `LocalViewed.browser.test.tsx`, `PrReview.browser.test.tsx`, `timelineActions.browser.test.tsx`, `timelineScrollClamp.browser.test.tsx`, `panelKeyboard.browser.test.tsx` (13/13).
- `NOT RUN: pnpm --filter @goat2/web test` (full all-files unit suite; ran all 15 affected unit test files + 6 affected `unit-compiled` test files).
- `NOT RUN: pnpm --filter @goat2/web test:browser` (full all-files browser suite; ran all 9 affected browser suites in Chromium).

## Independent Code C-Gate Review

- Round 1: `CHANGES_REQUIRED` — 2 P1 (`.ProseMirror` selector excluding main composer in `ThreadFind.tsx`; pure `useSyncExternalStore` selection read without render-time mutation in `filesBrowseRoot.ts`/`V1FilesSurface.tsx`), 3 P2 (in-place `surfaceId` revealSource clobber, `display: none` scrollTop reset in `V1PullRequestDetailSurface.tsx`, mid-dialog new-tab race in `terminalSurfaceClose.ts`), 3 P3 (single-pass shortcut resolution, stale comment, redundant variable).
- Round 2: `PASS` — 0 P0, 0 P1, 0 P2; all Round 1 P1/P2/P3 findings verified resolved with regression tests.

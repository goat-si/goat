# Part 3 TS: v1-lift wave 9 and memo / render-phase burndown (2026-12-10)

Lane TS-9 (Opus 5.5 with a Codex gpt-6.1-terra xhigh reviewer). Branch `goat2_part3-v1lift-wave9-ratchets`, base
`origin/goat2` @ `3bcc0f7e95` (after #5030, wave 8). `scripts/ratchets.json` and `docs/PROVENANCE.md` are left
untouched so parallel PRs cannot conflict; the coordinator lowers the ceilings after landing, and the provenance rows
are below.

## Counts (`pnpm check:ratchets` and `git grep` on base and head)

| Metric | Base `3bcc0f7e95` | Head |
|---|---|---|
| Non-test seam files importing packages/v1 shared or client-runtime (`git grep -l` on `apps/web/src/v1/seam`) | 236 | 231 |
| `manual-memo-hooks` | 60 / 69 | 47 / 69 |
| `use-render-phase-calls` | 45 / 49 | 40 / 49 |
| `react-compiler-bailouts`, `react-compiler-unlisted-bailouts` | 0 / 0 each | 0 / 0 each |

## v1-lift wave 9

Three pure GOAT 2 seam copies; each function body is identical to `packages/v1` (checked with `diff` on the bodies;
comments rewritten, private helpers unexported):

| GOAT 2 file | GOAT 1 source (packages/v1) | Lines | Consumers moved off packages/v1 |
|---|---|---|---|
| `apps/web/src/v1/seam/goat2/workspaceRelativePath.ts` | `shared/src/path.ts` (`workspaceRelativeFilePath`, `stripSlashPrefixedWindowsDrive`, `isNetworkPath`, `isUncPath`) | 5-7, 14-16, 168-216 | `components/chat/FileChangeInlineDiff.tsx`, `components/chatMarkdownFileLinks.ts`, `goat2/timeline/turnDiffSummaries.ts` |
| `apps/web/src/v1/seam/goat2/projectPathKey.ts` | `shared/src/path.ts` (`normalizeProjectPathForComparison` and its helpers) | 1-7, 37-67 | `uiStateStore.ts` |
| `apps/web/src/v1/seam/goat2/forge/visibleThreadPullRequests.ts` | `shared/src/threadPullRequests.ts` | 1-8 | `components/RightPanelTab.tsx` |

`workspaceRelativePath.ts` reuses `isWindowsAbsolutePath` from wave 5's `pathLinkTarget.ts` (same body as
`path.ts`). Four more consumers move to seam copies that already existed with parity tests:
`state/threadTerminals.ts` and `components/rightPanelSurfaceMenu.ts` to `goat2/terminal/terminalLabels.ts`,
`components/chat/ExpandedImagePreview.tsx` and `components/chat/UserVideoAttachment.tsx` to
`goat2/composer/videoMime.ts`. No non-test seam file imports `@goat/shared/terminalLabels` or `@goat/shared/video`
now. Left out: the digest-pinned `split:` folders (`timeline/messages-timeline/`, `palette/command-palette/`), so
their `path` and `threadPullRequests` imports stay.

Tests: `workspaceRelativePath.test.ts` (POSIX, drive, UNC, `/C:/` form, case folding, `..` escapes; parity
sweep of 2,366 grid and 2,000 seeded path/root pairs), `projectPathKey.test.ts` (roots, bare drive, folding; parity sweep of 5,070
paths), `visibleThreadPullRequests.test.ts` (parity over all 781 source mixes up to four links). Mutation checks: the
case fold, the `..` depth guard and the dismissed-source filter each failed the tests; dropping `isRootPath` in
`projectPathKey.ts` survived because it is equivalent (the empty-result fallback and the drive rule give the same
output for every root).

## Memo hooks (60 -> 47)

Each removal was checked in the output of `oxc-transform-react` (the compiler apps/web ships): the value now lands
in a cache block keyed on the old deps or finer ones.

- `goat2/composer/useThreadComposerState.ts`: `buildSubmitPayload`, `snapshotForSend`,
  `restoreAfterFailedSend`, `clearAfterSend`, `recordSent`, `navigateHistory`, `stashCurrentDraft`,
  `restoreStashEntry`, `deleteStashEntry`. No other callback or effect in the hook depends on them, and the
  consumers (`threads/thread-mode/ThreadColumn.tsx`, `app/BotChat.tsx`, `useMainComposerBridge.tsx`) call them only
  in handlers and inline closures, never as effect or memo inputs.
- `goat2/timeline/V1ThreadTimeline.tsx`: `handleCiteAssistantText`, `runShellCommand`, `turnDiffSummaries`.
- `goat2/sidebar/ThreadSidebarList.tsx`: `handleOpenThreadRef` (cached on `onOpenThread`, as the memoized rows need).
- Tried and reverted, because the plain `unit` Vitest project (no compiler) failed: `V1ThreadTimeline`
  `projectedItemsById`, `childProjected` and `steerSources` (a new identity each render broke the
  exactly-one-render streaming test, the follow and the outbox tests), and `MessagesTimeline` `timelineEntries` and
  `filteredRows` (`rowsFilter.test.ts` allows only the recorded adaptations to that lifted file). `DeviceStreamView`
  `onResetReady`/`onInputCancel` were cached by the compiler too, but the ratchet does not count lifted non-seam v1
  files (`MessagesTimeline`, the device views), so that edit and its `adapted:` pin change were dropped.
- Kept: the `useComposerTriggers` and setter callbacks (TipTap extension and effect inputs), ref callbacks
  (`DeviceStreamView` `attachMjpegImage`/`mountCanvas`/`hostRef`, the device viewports' `mountViewer`, the sidebar
  `attachList`), and everything wave 8 kept for its stated reasons.

## useRenderPhase (45 -> 40)

- `goat2/useComposerAttachmentUploads.ts`: `transport` reads `client.uploadHttpBase` through
  `useSyncExternalStore(client.subscribe, ...)`. Before, a transport swap that changed only the upload address (the
  connection stayed open) left uploads off until something else re-rendered the composer. The new test
  `useComposerAttachmentUploads.transport.test.tsx` fails on the old code (`Expected "true", Received "false"`) and
  passes now; it is also in the `unit-compiled` list.
- `goat2/composer/ComposerVoiceControl.tsx`: `local` comes from `useSyncExternalStore` on
  `subscribeDesktopHostEndpoint`, the event `hostHttpBase()` follows.
- `goat2/timeline/V1ThreadTimeline.tsx`: `hasActiveComposer` is `mainComposer !== null`; the handle ref the old
  read used is built from that same subscribed `useMainComposer(threadId)`.
- `goat2/forge/PrMilestone.tsx`, `goat2/forge/PrAssignees.tsx`: the per-port entry lookup is a plain call the
  compiler caches on `(port, scopeKey)`; the subscribe closure is cached on the entry, so a mounted reader keeps one
  listener and the cache never evicts an entry with a listener. The state itself was already read through
  `useSyncExternalStore`. Known edge: an entry evicted between a render and its passive subscribe (only possible with
  128 idle entries on one port) stays held by that reader until its key changes.

## Review

See the PR for the final head. Codex gpt-6.1-terra xhigh: results recorded in the PR body.

## Verification

Commands, on the final head: apps/web `vitest run --project unit --project unit-compiled`;
`NODE_OPTIONS=--max-old-space-size=6144 pnpm -r typecheck`; `pnpm check:ratchets`;
`node scripts/react-compiler-bailouts.ts`; `pnpm check:i18n`; `python3 scripts/v1-lift.py --check`;
`node scripts/check-discipline.ts origin/goat2 HEAD`. Counts are in the PR body.

NOT RUN: browser-mode Vitest (`*.browser.test.tsx`), Playwright e2e, a manual pass in the running app (no visible
change is expected).

## Open Gaps

- Ceilings: after landing, lower `manual-memo-hooks` to 47 and `use-render-phase-calls` to 40 in
  `scripts/ratchets.json` (coordinator).
- `projectedItemsById`, `childProjected` and `steerSources` can go once the timeline tests run compiled (they need
  stable identities only without the compiler).
- The three clock reads (`SidebarOpenSubagent`, `WorktreeTableSection`, `useComputerUseSessions`) could move to a
  subscribed minute clock, which changes when labels refresh; left for a slice that wants that behavior.

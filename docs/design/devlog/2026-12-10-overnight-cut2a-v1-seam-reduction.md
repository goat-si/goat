# Overnight Cut 2A: v1 seam imports of packages/v1 moved to @goat2/client (2026-12-10)

Lane Overnight-Cut2-Prep, branch `goat2_overnight-cut2-prep-shared-to-client`, base `origin/goat2` `c4a7d510bc`
(decision D-2026-12-10-B, Cut 2A; Cut 1 precedent: [2026-12-10-p3-client-convergence-cut1.md](./2026-12-10-p3-client-convergence-cut1.md)).

## Goal and limits

Lower `v1-seam-pkg-v1-imports` (non-test files under `apps/web/src/v1/seam` importing `@goat/shared` or
`@goat/client-runtime`, `scripts/lib/ratchet-part-hot-w4.ts`) by moving pure modules into `@goat2/client`, without touching
the files two open lanes own: `apps/mobile/`, `apps/web/src/bot/`, `apps/web/src/settings/slack*`, `apps/web/src/v1/terminal/`,
`seam/goat2/terminal/`, any `mux*` path, `packages/goat2-client/src/index.ts` (MUX-4 #5080 edits it) and
`scripts/ratchets.json` (the lowered ceiling lands in Cut 2B).

## Audit

201 seam files at the base, 64 of them importing more than one specifier, across 82 specifiers. The biggest single
win was `@goat/client-runtime/environment` (66 files), which the seam used only for the five scoped-key helpers.

`@goat2/client` may import only `@goat2/contracts-rs` and its own files (`goat2-client-impure-imports`), so a module can
move only when it and everything it imports are free of Effect, `@goat/contracts` runtime values and DOM or Node types.
The dependency closure of every specifier (scratch audit, not committed) sorted them:

- Movable now: scoped refs (made generic over the id types), remote-reports, user-input-draft, thread-link-paste,
  locales, diff-count, line-counts (structural turn item type), workspace-basename-lookup, path, fileLinks,
  markdownLinks, composerTrigger, claudeCompaction, codexArtifactTemplates, vizChartRuntime, filePreview (with
  mediaPreview, image, video).
- Deferred, movable with work: `chartJson` (1,805 lines) and `work-log/command-label` (1,446 lines) must be split
  under the 1,000-line ceiling (`file-lines-over-1000` applies to `packages/goat2-client`) and clear one file between
  them; `themePalettes` (10 files) is answered for the web by the seam bridge `seam/packages/shared/src/themePalettes.ts`
  through `vite-plugin-v1.ts` and needs `LEGACY_THEME_ID_ALIASES`; `clock` has its own seam bridge; `mcpApp` needs a
  `legacyT3Names` constant and `effect/Predicate`; `threadPullRequests` returns contract link types.
- Not movable as files: `state/runtime` (25 files: `AtomCommandResult` is Effect's async result), `state/models`
  (24: the thread shell is built from `@goat/contracts` branded and schema types), `state/shell`, `state/threads`,
  `connection`, `goatBot`, `source-control-clients` (the source-control registry), `keybindings` and `htmlRender`
  (contract constants), the markdown pipeline (unified/remark). These need GOAT 2 replacements, not moves; routing them
  through another seam file would only hide the import from the ratchet.

## Change

- Modules `git mv`-ed to `packages/goat2-client/src/shared/` (a new folder, clear of MUX-4's new files in `src/`), each
  behind its own subpath export in one block of `packages/goat2-client/package.json` (`@goat2/client/scoped-refs`,
  `/remote-reports`, `/user-input-draft`, `/thread-link-paste`, `/locales`, `/diff-count`, `/line-counts`,
  `/workspace-basename-lookup`, `/path`, `/file-links`, `/markdown-links`, `/composer-trigger`, `/claude-compaction`,
  `/codex-artifact-templates`, `/viz-chart-runtime`, `/file-preview`, `/media-preview`, `/image-mime`, `/video-mime`).
  Their tests moved with them unless they need `@goat/contracts`, remark or `node:vm`; those stay in `packages/v1`
  and test through the re-export.
- Each `packages/v1` file left behind is `export * from "@goat2/client/<subpath>"`, recorded with an `adapted:` line in
  the new `scripts/v1-lift.d/cut2a_client.txt`. `environment/scoped.ts` keeps v1's branded signatures and delegates
  to the generic `@goat2/client/scoped-refs`; the key rule (`<environmentId>:<localId>`, project id first when a ref
  carries both) is unchanged. `packages/v1/shared` now depends on `@goat2/client` (+3 lockfile lines), as
  `packages/v1/client-runtime` already did.
- Seven exports only v1 tests call (`formatClaudeResumeCompactionQuestion`, `isWorkspacePreviewEntryPath`,
  `isSvgAttachment`, `isWindowsShellOs`, `isWslSharePath`, `windowsHostPathKey`, `GOAT_VIZ_CHART_RUNTIME_MAX_BYTES`)
  stay in their `packages/v1` files next to the re-export, so `ts-orphan-exports-and-stubs` stays within its ceiling
  and v1's API and tests are unchanged.
- Code changes beyond the move: three non-null assertions in `path.ts` rewritten without `!`
  (`split` always yields a first element, `isWindowsDrivePath` guarantees a first character, the MSYS group is
  required), and per-file `declare const URL` / `TextDecoder` like `safeHttpUrl.ts`.
- 85 seam files repointed to the subpaths. `parseScopedThreadKey` callers use the new
  `seam/goat2/scopedThreadKey.ts`, which brands the parsed ids with the `@goat/contracts` makers. Two `split:` digests
  (`palette.txt`, `timeline.txt`) and `docs/v1-lift-inventory.md` were regenerated.

## Numbers

| Measure | Before | After |
|---|---|---|
| `v1-seam-pkg-v1-imports` | 201 | 150 |
| `goat2-client-impure-imports` | 0 | 0 |
| `ts-orphan-exports-and-stubs` | 298 | 298 |

## Remaining for Cut 2B (150 files)

By specifier, number of seam files; a file is cleared only when all of its specifiers are gone.

| Specifier | Files | Seam files |
|---|---|---|
| `@goat/client-runtime/state/runtime` | 25 | `browser/openFileInPreview.ts`, `components/chat/ChatMarkdownMedia.tsx`, `components/chat/ExpandedImagePreview.tsx`, `components/chatMarkdownFileLinks.ts`, `components/settings/ProviderHostMatrix.commands.ts`, `editorPreferences.ts`, `goat2/WorkspaceRestoreBanner.tsx`, `goat2/diskUsage.ts`, `goat2/forge/V1GitActionControlsParts.tsx`, `goat2/palette/command-palette/paletteProjectSubmit.tsx`, `goat2/palette/command-palette/usePaletteActionItems.tsx`, `goat2/projectScriptActions.ts`, `hooks/useProjectGroupUpdate.ts`, `hooks/useSettings.ts`, `state/device.ts`, `state/preview.ts`, `state/projects.ts`, `state/review.ts`, `state/server.ts`, `state/shell.ts`, `state/sourceControl.ts`, `state/terminal.ts`, `state/threads.ts`, `state/use-atom-query-runner.ts`, `state/vcs.ts` |
| `@goat/client-runtime/state/models` | 24 | `components/chat/ThreadDetailsThreadPrRows.tsx`, `components/sidebar/SidebarOpenSubagent.tsx`, `goat2/details/V1ThreadDetailsPopover.tsx`, `goat2/newThreadDraft.ts`, `goat2/sideChat/sideChatPort.ts`, `goat2/sideChat/sideChatTabs.ts`, `goat2/sidebar/SidebarSearchResults.tsx`, `goat2/sidebar/ThreadSidebarGroupedViews.tsx`, `goat2/sidebar/ThreadSidebarList.tsx`, `goat2/sidebar/ThreadSidebarProjectsView.tsx`, `goat2/sidebar/ThreadSidebarVirtualList.tsx`, `goat2/sidebar/cardShell.ts`, `goat2/sidebar/sidebarPartitionCache.ts`, `goat2/sidebar/sidebarProjects.ts`, `goat2/sidebar/sidebarStatusCounts.ts`, `goat2/sidebar/threadMenu.ts`, `goat2/terminal/projectScriptRun.ts`, `goat2/terminal/projectScripts.tsx`, `hooks/useAddProjectTargets.ts`, `hooks/useHandleNewThread.ts`, `hooks/useScratchProject.ts`, `packages/client-runtime/src/state/threads.ts`, `state/decisionInbox.ts`, `state/entities.ts` |
| `@goat/shared/themePalettes` | 10 | `components/chat/liveVisualShell.ts`, `goat2/AppearanceSettingsScreen.tsx`, `goat2/ThemeImportRow.tsx`, `goat2/ThemeSearchRow.tsx`, `goat2/appearanceHostSync.ts`, `goat2/appearanceThemeImport.ts`, `goat2/themeFileImport.ts`, `hooks/useHtmlRenderTheme.ts`, `openVsxThemeLibrary.ts`, `themePalette.ts` |
| `@goat/client-runtime/source-control-clients` | 9 | `goat2/forge/V1PullRequestDetailSurface.tsx`, `goat2/forge/V1PullRequestTimeline.tsx`, `goat2/forge/usePrReview.ts`, `goat2/palette/command-palette/usePaletteActionItems.tsx`, `hooks/useOpenPanelPullRequestUrl.ts`, `hooks/usePullRequestLinking.ts`, `lib/openPullRequestLink.ts`, `state/pullRequests.ts`, `state/vcs.ts` |
| `@goat/client-runtime/state/thread-sort` | 9 | `goat2/sidebar/Goat2SidebarLaunchGroup.tsx`, `goat2/sidebar/ThreadSidebarGroupedViews.tsx`, `goat2/sidebar/ThreadSidebarList.tsx`, `goat2/sidebar/ThreadSidebarProjectsView.tsx`, `goat2/sidebar/ThreadSidebarVirtualList.tsx`, `goat2/sidebar/sidebarPartitionCache.ts`, `goat2/sidebar/sidebarProjectActivity.ts`, `goat2/sidebar/sidebarProjects.ts`, `hooks/useThreadActionMenu.ts` |
| `@goat/client-runtime/state/thread-settled` | 8 | `components/sidebar/SidebarSnoozeMenuButton.tsx`, `goat2/GeneralSettingsSnooze.tsx`, `goat2/generalSnoozePrefs.ts`, `goat2/sidebar/ThreadSidebarList.tsx`, `goat2/sidebar/cardShell.ts`, `goat2/sidebar/threadMenu.ts`, `goat2/sidebar/useSidebarRowActions.ts`, `goat2/timeline/ThreadStatusLineBanner.tsx` |
| `@goat/client-runtime/operations/projects` | 7 | `goat2/palette/command-palette/OpenCommandPaletteDialog.tsx`, `goat2/palette/command-palette/paletteGroups.tsx`, `goat2/palette/command-palette/paletteProjectSubmit.tsx`, `goat2/palette/command-palette/usePaletteAddProjectState.tsx`, `goat2/palette/command-palette/usePaletteInputState.tsx`, `goat2/palette/command-palette/usePaletteViewNavigation.tsx`, `hooks/useNewProject.ts` |
| `@goat/client-runtime/state/shell` | 7 | `components/ProjectFavicon.tsx`, `components/RightPanelTab.tsx`, `components/sidebar/launchingThreads.ts`, `goat2/composer/ThreadComposerBannerStack.tsx`, `goat2/composer/threadComposerBanners.ts`, `packages/client-runtime/src/state/threads.ts`, `state/entities.ts` |
| `@goat/shared/htmlRender` | 7 | `components/chat/LiveVisualFrame.tsx`, `components/chat/LiveVisualFullscreenDialog.tsx`, `components/chat/liveVisualArtifact.ts`, `components/chat/liveVisualShell.ts`, `goat2/timeline/messages-timeline/rowStability.ts`, `goat2/timeline/messages-timeline/types.ts`, `hooks/useHtmlRenderTheme.ts` |
| `@goat/client-runtime/state/thread-requests` | 6 | `goat2/dock/DockQueueChrome.tsx`, `goat2/dock/requests.ts`, `goat2/dock/useRequestDock.tsx`, `goat2/inbox/InboxRequestCards.tsx`, `goat2/inbox/feed.ts`, `state/decisionInbox.ts` |
| `@goat/shared/keybindings` | 6 | `components/chat/liveVisualShell.ts`, `goat2/KeyboardShortcutsDialog.tsx`, `goat2/V1ThreadTerminal.tsx`, `goat2/keybindingsStore.ts`, `goat2/sideChat/sideChatPort.ts`, `goat2/terminal/projectScriptRun.ts` |
| `@goat/client-runtime/goatBot` | 5 | `goat2/botHome/BotTaskPullRequestChips.tsx`, `goat2/face/BotFaceV1.tsx`, `goat2/face/faceArt.ts`, `goat2/face/faceShell.ts`, `goat2/face/useBotFace.ts` |
| `@goat/client-runtime/state/fleet` | 5 | `goat2/fleet/FleetMachineSessionsPanel.tsx`, `goat2/fleet/FleetMachinesTable.tsx`, `goat2/fleet/FleetScreen.tsx`, `goat2/fleet/fleetAdapter.ts`, `goat2/fleet/fleetHelpers.ts` |
| `@goat/client-runtime/state/launch-fold` | 5 | `goat2/sidebar/Goat2SidebarLaunchGroup.tsx`, `goat2/sidebar/ThreadSidebarList.tsx`, `goat2/sidebar/launchFoldFamilies.ts`, `goat2/sidebar/launchGroupShowMore.ts`, `goat2/sidebar/sidebarPartitionCache.ts` |
| `@goat/shared/goatMcpToolPresentation` | 5 | `components/chat/turnArtifactTargets.ts`, `goat2/botHome/workerStepTools.ts`, `goat2/timeline/messages-timeline/types.ts`, `goat2/timeline/messages-timeline/visibleEntries.ts`, `goat2/timeline/messages-timeline/workEntryLabels.ts` |
| `@goat/client-runtime/connection` | 4 | `components/settings/scopedSettings.ts`, `connection/desktopLocal.ts`, `goat2/palette/command-palette/usePaletteAddProjectState.tsx`, `state/environments.ts` |
| `@goat/client-runtime/state/thread-list-priority` | 4 | `goat2/sidebar/ThreadSidebarGroupedViews.tsx`, `goat2/sidebar/ThreadSidebarList.tsx`, `goat2/sidebar/sidebarPartitionCache.ts`, `goat2/sidebar/sidebarRowLayout.ts` |
| `@goat/client-runtime/work-log/presentation` | 4 | `goat2/timeline/messages-timeline/deriveRows.ts`, `goat2/timeline/messages-timeline/types.ts`, `goat2/timeline/messages-timeline/workEntryLabels.ts`, `goat2/timeline/messages-timeline/workGroupRows.ts` |
| `@goat/shared/paletteSearch` | 4 | `goat2/palette/command-palette/usePaletteProjectRows.tsx`, `goat2/sidebar/ThreadSidebarList.tsx`, `state/queries.ts`, `state/threadOpens.ts` |
| `@goat/client-runtime/state/filesystem` | 3 | `goat2/palette/command-palette/paletteKeyboard.tsx`, `goat2/palette/command-palette/usePaletteAddProjectState.tsx`, `goat2/palette/command-palette/usePaletteBrowse.tsx` |
| `@goat/client-runtime/state/subagentRuntime` | 3 | `goat2/timeline/messages-timeline/deriveRows.ts`, `goat2/timeline/messages-timeline/turnFolds.ts`, `goat2/timeline/messages-timeline/visibleEntries.ts` |
| `@goat/client-runtime/state/thread-execution` | 3 | `goat2/composer/ThreadComposerBannerStack.tsx`, `goat2/composer/goalBannerItem.tsx`, `goat2/composer/threadComposerBanners.ts` |
| `@goat/client-runtime/work-log/item-detail` | 3 | `components/chat/FileChangeInlineDiff.tsx`, `components/chat/TurnArtifactCards.tsx`, `goat2/timeline/messages-timeline/workGroupRows.ts` |
| `@goat/shared/mcpApp` | 3 | `components/chat/McpAppFrame.tsx`, `goat2/timeline/messages-timeline/rowStability.ts`, `goat2/timeline/messages-timeline/types.ts` |
| `@goat/client-runtime/environment` | 2 | `goat2/terminal/projectScriptRun.ts`, `goat2/terminal/terminalMove.tsx` |
| `@goat/client-runtime/handoff` | 2 | `components/chat/V2LifecycleRow.tsx`, `goat2/timeline/messages-timeline/rowStability.ts` |
| `@goat/client-runtime/state/cloud-task` | 2 | `goat2/timeline/messages-timeline/rowPlacement.ts`, `goat2/timeline/messages-timeline/types.ts` |
| `@goat/client-runtime/state/fleet-heat` | 2 | `goat2/fleet/FleetAnalysis.tsx`, `goat2/fleet/fleetAdapter.ts` |
| `@goat/client-runtime/state/thread-search` | 2 | `goat2/sidebar/ThreadSidebarList.tsx`, `state/queries.ts` |
| `@goat/client-runtime/thread-reference` | 2 | `goat2/palette/command-palette/usePaletteSession.tsx`, `lib/copyThreadReference.ts` |
| `@goat/client-runtime/work-log/command-label` | 2 | `goat2/botHome/workerStepTools.ts`, `goat2/timeline/messages-timeline/workEntryLabels.ts` |
| `@goat/shared/preview` | 2 | `browserHistoryStore.ts`, `goat2/browser/V1BrowserTab.tsx` |
| `@goat/shared/serverSettings` | 2 | `hooks/useSettings.ts`, `state/server.ts` |
| `@goat/shared/threadLinks` | 2 | `components/chat/MarkdownThreadLink.tsx`, `goat2/sidebar/threadMenu.ts` |
| `@goat/shared/toolOutput` | 2 | `goat2/timeline/hostItems.ts`, `goat2/timeline/messages-timeline/visibleEntries.ts` |
| `@goat/client-runtime/change-request-links` | 1 | `hooks/useOpenPanelPullRequestUrl.ts` |
| `@goat/client-runtime/clock` | 1 | `goat2/face/useBotFace.ts` |
| `@goat/client-runtime/media-source` | 1 | `components/chat/ExpandedImagePreview.tsx` |
| `@goat/client-runtime/pull-request-link-input` | 1 | `components/pullRequest/LinkPullRequestDialog.tsx` |
| `@goat/client-runtime/state/attachments` | 1 | `goat2/composer/ComposerAttachmentStrip.tsx` |
| `@goat/client-runtime/state/command-output` | 1 | `goat2/timeline/commandOutput.ts` |
| `@goat/client-runtime/state/fleet-connection` | 1 | `goat2/fleet/fleetAdapter.ts` |
| `@goat/client-runtime/state/project-grouping` | 1 | `goat2/palette/command-palette/usePaletteAddProjectState.tsx` |
| `@goat/client-runtime/state/projects` | 1 | `goat2/palette/command-palette/usePaletteProjectRows.tsx` |
| `@goat/client-runtime/state/provider-instance-display` | 1 | `goat2/fleet/fleetAdapter.ts` |
| `@goat/client-runtime/state/subagent-display` | 1 | `components/chat/V2LifecycleRow.tsx` |
| `@goat/client-runtime/state/thread-inbox` | 1 | `components/sidebar/launchingThreads.ts` |
| `@goat/client-runtime/state/threads` | 1 | `state/decisionInbox.ts` |
| `@goat/client-runtime/storage-migration` | 1 | `lib/storage.ts` |
| `@goat/client-runtime/thread-pull-request-compatibility` | 1 | `goat2/palette/command-palette/usePaletteActionItems.tsx` |
| `@goat/client-runtime/thread-pull-requests` | 1 | `components/RightPanelTab.tsx` |
| `@goat/client-runtime/user-message` | 1 | `goat2/timeline/messages-timeline/deriveRows.ts` |
| `@goat/client-runtime/work-log/computer-use` | 1 | `components/chat/ComputerUseRunCard.tsx` |
| `@goat/client-runtime/work-log/file-change-diff` | 1 | `components/chat/FileChangeInlineDiff.tsx` |
| `@goat/client-runtime/worktree-setup` | 1 | `goat2/timeline/messages-timeline/rowPlacement.ts` |
| `@goat/shared/assistantCitations` | 1 | `components/chat/AssistantCitationChip.tsx` |
| `@goat/shared/chartJson` | 1 | `components/chat/ChartJsonCard.tsx` |
| `@goat/shared/markdownPipeline` | 1 | `goat2/BotMarkdown.tsx` |
| `@goat/shared/terminalOutput` | 1 | `goat2/timeline/commandOutput.ts` |
| `@goat/shared/threadFindText` | 1 | `goat2/timeline/ThreadFind.tsx` |
| `@goat/shared/threadPullRequests` | 1 | `goat2/palette/command-palette/usePaletteActionItems.tsx` |
| `@goat/shared/toolActivity` | 1 | `goat2/timeline/messages-timeline/workEntryLabels.ts` |
| `@goat/shared/usageMerge` | 1 | `goat2/usage/TokensCostView.tsx` |

Cut 2B order once MUX-4 (#5080) and B10-UX-5 land: the three `seam/goat2/terminal/` files (scoped refs and `keybindings`/`state/models`), then the deferred movable modules above, then GOAT 2 replacements for the thread shell and atom command types, which clear the largest groups; lower the `scripts/ratchets.json` ceiling in the same change.


## Verification (branch head)

- `python3 scripts/v1-lift.py --check`: 1571 lifted, 228 bridges, 69 externals, 0 problems.
- `node scripts/check-ratchets.ts`: exit 0; `v1-seam-pkg-v1-imports` 150 / 201 (LOWERABLE), `goat2-client-impure-imports` 0,
  `web-v1-inward-imports` 0, `web-v1-lift-outward-imports` 0, `react-compiler-bailouts` 0, `react-effect-hooks` 141,
  `manual-memo-hooks` 37, `use-render-phase-calls` 35, `file-lines-over-1000` 0, `non-null-assertions` 0,
  `ts-orphan-exports-and-stubs` 298 / 300.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings. `pnpm check:i18n`: 0 problems.
- `packages/goat2-client`: `tsc -p tsconfig.json` exit 0; `vitest run`: 109 files, 1,098 tests passed.
- `packages/v1/shared` and `packages/v1/client-runtime`: `tsc --noEmit` exit 0; the tests left in v1 for moved modules
  (path, image, filePreview, vizChartRuntime, markdownLinks, composerTrigger: 373 tests; userInputDraft, lineCounts,
  environment: 21; contextWindow: 22) passed.
- `apps/web`: `tsc -p tsconfig.json` and `scripts/tsc-v1.mjs tsconfig.v1.json` exit 0 (8 GB heap; the default heap runs
  out of memory on this machine). `vitest related --project unit --project unit-compiled` over the changed seam files:
  batch 1, 612 files, 4,358 passed, 1 skipped; batch 2, 349 files, 2,555 passed, 1 skipped.
- Review: Codex gpt-6.1-terra xhigh, read-only, two rounds. Round 1: P1 (seven test-only exports became orphans in
  `@goat2/client`, `ts-orphan-exports-and-stubs` 305 / 300) and P3 (scoped key rule for refs carrying both ids); both
  fixed in the third commit. Round 2: no P0/P1.
- `pnpm -r --workspace-concurrency=1 typecheck` (8 GB heap): exit 0.
- `apps/mobile`: `expo export --platform ios` to a scratch folder built the Hermes bundle (36 MB), so Metro resolves the
  phone's `@goat/shared` imports through the re-exports into `@goat2/client`. No `apps/mobile` file changed.

NOT RUN: GOAT Dev iPhone simulator boot (no runtime change under `apps/mobile`; the bundle export above covers module
resolution); full `apps/web` unit suite beyond the related tests; Playwright e2e; cross-platform full CI.

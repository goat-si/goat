# Wave B Cut 2B: v1 seam imports of packages/v1 burned down into @goat2/client (2026-12-11)

Lane Wave B Cut 2B, branch `goat2_waveb-cut2b-v1-seam-burndown`, base `origin/goat2` `e181d82dbc` (after Cut 2A #5086;
devlog [2026-12-10-overnight-cut2a-v1-seam-reduction.md](./2026-12-10-overnight-cut2a-v1-seam-reduction.md)).

## Goal and limits

Lower `v1-seam-pkg-v1-imports` (non-test files under `apps/web/src/v1/seam` importing `@goat/shared` or
`@goat/client-runtime`) from 150 to 105 or less, the same way Cut 2A did: pure code moves into `@goat2/client` behind
its own subpath export, the `packages/v1` file it left keeps v1's import path as a re-export, and `scripts/v1-lift.d`
records the adapted bytes. Files left alone because sibling lanes own them: `seam/goat2/composer/`,
`timeline/assetUrl(s).ts`, `timeline/workGroupRows.ts`, `timeline/threadActivity.ts`,
`browser/RemoteBrowserLiveView.tsx`, `browser/remoteBrowserTabs.ts`, the sidebar hover card and tooltip components,
`apps/mobile/`, `apps/desktop/`, `crates/`, `scripts/ratchets.json` (the ceiling stays 201; lowering it is the
coordinator's call) and `packages/goat2-client/src/index.ts`.

## Audit

What is left in the seam is mostly typed by v1 contracts: `state/runtime` (Effect's async result, 19 files),
`state/models` (the thread shell built from branded contract types), `source-control-clients` (the forge registry),
the keybinding tables (contract command lists) and the work-log presentation. Those need GOAT 2 replacements, not moves.
Clusters that could move cleanly, because they read only plain fields or their contract types have a structural or
`@goat2/contracts-rs` equivalent:

- thread ordering and pin keys (`state/threadSort.ts`), the snooze menu (`state/threadSettled.ts`; the setting type
  and its default are already `@goat2/contracts-rs` `SnoozePreset` and `DEFAULT_HOST_SETTINGS.snoozePresets`);
- the theme palettes and the Visualize protocol and theme (`themePalettes.ts`, `oklabMix.ts`, most of `htmlRender.ts`);
- Fleet row shapes and heat tiers, made generic over the contract-typed fields like Cut 2A's scoped refs;
- the connection phase, folder-browse helpers and match scoring, MCP App references, the bot face head art and motion,
  bot pull request chips, the keybinding chord parser and event-code table, the thread list section union, the
  assistant Insight test and the answer-draft seeding.

Left out on purpose: `paletteSearch` and `git` branch prefixes, `storageMigration` and `assistantCitations` (they
need the v1 legacy-name table, which stays in `@goat/contracts`), `preview` (throws an Effect tagged error),
`turnItemDetailRevision` (Effect `DateTime`), and frame-height fitting (its ceiling is a v1 contract constant).

## Change

- 15 new `@goat2/client` subpaths in one block of `packages/goat2-client/package.json` (after Cut 2A's):
  `thread-sort`, `snooze-presets`, `theme-palettes`, `fleet-rows`, `connection-phase`, `filesystem-browse`,
  `search-ranking`, `bot-pull-request-chips`, `mcp-app`, `assistant-insights`, `keybinding-shortcut`,
  `thread-list-section`, `html-render`, `bot-face-head`, `bot-face-motion`; `seedUserInputDraftAnswers` joined
  `user-input-draft`. Whole files were `git mv`-ed where they moved whole (threadSort, themePalettes, oklabMix,
  searchRanking, mcpApp, faceHead, faceMotion, the pull request chip test).
- Code changes beyond the move, all on inputs v1 never produced or with equal results: Effect `DateTime` round trips
  became `new Date(...)` in the snooze menu; a snooze preset day the client cannot name (the GOAT 2 contract allows
  any string) is left out of the menu; `Predicate.isObject` became a local guard with the same test; six non-null
  assertions were rewritten (five in `threadSort.ts`, one in `deriveSemanticColors`, which keeps its key order); `TextEncoder` is declared per file
  like Cut 2A's `TextDecoder`.
- `packages/v1` keeps what needs v1: the legacy theme-id aliases and reserved ids, the MCP App output key, frame
  fitting and the Visualize frame document (so the web's `./themePalettes.ts` redirect still gives it the code-well
  palette), and exports only v1 tests call (`planPinnedMove`, `faceMotionStillFraction`, `readGoatVizStateWrite`,
  eight MCP App helpers), so `ts-orphan-exports-and-stubs` stays at 298.
- Seam: the web's default palettes with DESIGN.md's code well moved from the `@goat/shared/themePalettes` bridge into
  `seam/goat2/themePaletteColors.ts`, which the bridge re-exports. Six seam files now import the v1-free seam bridges
  they already resolved to (`seam/packages/client-runtime/src/connection/index.ts`, `state/threadRequests.ts`,
  `state/projects.ts`, `state/filesystem.ts`) by path, as `seam/state/decisionInbox.ts` does; nothing imports
  `@goat/client-runtime/connection` any more, so the lift dropped that alias. The bridges' verbatim copies of
  `seedUserInputDraftAnswers`, the browse helpers and the connection phase union now come from `@goat2/client`.
  Four seam functions became generic over the fields they read (`statusSectionCounts`, `listSideChatThreads`,
  `projectOfFolder`, `ProjectFaviconProject` over the contract project shell), and `useAddProjectTargets` takes its
  never-read project as `unknown`.
- `scripts/v1-lift.d/cut2b_client.txt` holds the new `adapted:` records; `v1_packages.txt` (threadSettled) and
  `timeline_render.txt` (htmlRender) were re-pinned; the `palette.txt` and `timeline.txt` `split:` digests and
  `docs/v1-lift-inventory.md` were regenerated.

## Numbers

| Measure | Before | After |
|---|---|---|
| `v1-seam-pkg-v1-imports` | 150 | 103 |
| `goat2-client-impure-imports` | 0 | 0 |
| `ts-orphan-exports-and-stubs` | 298 | 298 |
| `web-v1-inward-imports` | 0 | 0 |
| `react-compiler-bailouts` | 0 | 0 |

Seam files cleared (47): `components/ProjectFavicon.tsx`, `components/chat/LiveVisualFrame.tsx`, `components/chat/McpAppFrame.tsx`, `components/chat/liveVisualArtifact.ts`, `components/chat/liveVisualShell.ts`, `components/settings/scopedSettings.ts`, `components/sidebar/SidebarSnoozeMenuButton.tsx`, `connection/desktopLocal.ts`, `goat2/AppearanceSettingsScreen.tsx`, `goat2/BotMarkdown.tsx`, `goat2/GeneralSettingsSnooze.tsx`, `goat2/KeyboardShortcutsDialog.tsx`, `goat2/ThemeImportRow.tsx`, `goat2/ThemeSearchRow.tsx`, `goat2/appearanceHostSync.ts`, `goat2/appearanceThemeImport.ts`, `goat2/botHome/BotTaskPullRequestChips.tsx`, `goat2/details/V1ThreadDetailsPopover.tsx`, `goat2/dock/DockQueueChrome.tsx`, `goat2/dock/requests.ts`, `goat2/dock/useRequestDock.tsx`, `goat2/face/faceArt.ts`, `goat2/fleet/FleetAnalysis.tsx`, `goat2/fleet/FleetMachineSessionsPanel.tsx`, `goat2/fleet/FleetMachinesTable.tsx`, `goat2/fleet/FleetScreen.tsx`, `goat2/fleet/fleetHelpers.ts`, `goat2/generalSnoozePrefs.ts`, `goat2/inbox/InboxRequestCards.tsx`, `goat2/inbox/feed.ts`, `goat2/palette/command-palette/OpenCommandPaletteDialog.tsx`, `goat2/palette/command-palette/paletteKeyboard.tsx`, `goat2/palette/command-palette/usePaletteBrowse.tsx`, `goat2/palette/command-palette/usePaletteInputState.tsx`, `goat2/sideChat/sideChatTabs.ts`, `goat2/sidebar/sidebarProjectActivity.ts`, `goat2/sidebar/sidebarRowLayout.ts`, `goat2/sidebar/sidebarStatusCounts.ts`, `goat2/sidebar/useSidebarRowActions.ts`, `goat2/terminal/terminalMove.tsx`, `goat2/themeFileImport.ts`, `goat2/usage/TokensCostView.tsx`, `hooks/useAddProjectTargets.ts`, `hooks/useHtmlRenderTheme.ts`, `hooks/useThreadActionMenu.ts`, `openVsxThemeLibrary.ts`, `state/environments.ts`.

## What is left (103 files)

The biggest groups: `state/runtime` (Effect async command results), `state/models` and `state/shell` (the v1 thread
shell and project types), `source-control-clients`, the work-log presentation and MCP tool presentation in the
timeline, the launch fold, thread list priority and thread search in the sidebar, and the keybinding defaults. They need
GOAT 2 replacements for the thread shell and command result types rather than more moves.

## Verification (branch head)

Observed on the branch head (`a2425d4766` plus this devlog), on a Linux lane machine:

- `python3 scripts/v1-lift.py --check`: 1571 lifted, 227 bridges, 69 externals, 0 problems.
- `pnpm check:ratchets`: exit 0; `v1-seam-pkg-v1-imports` 103 / 201 (LOWERABLE; was 150), `goat2-client-impure-imports`
  0, `web-v1-inward-imports` 0, `react-compiler-bailouts` 0, `non-null-assertions` 0, `file-lines-over-1000` 0,
  `ts-orphan-exports-and-stubs` 298 / 300.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings. `pnpm check:i18n`: 0 problems.
- `pnpm --filter @goat2/client test` (`vitest run` in `packages/goat2-client`): 116 files, 1,153 tests passed.
- `packages/v1` vitest over the touched modules: shared (htmlRender, keybindings, markdownPipeline, mcpApp,
  paletteSearch, searchRanking, themePalettes) 10 files, 146 passed; client-runtime (connection/presentation, goatBot,
  operations/projects, state/filesystem, fleet*, launchFold, threadListPriority, threadRequests, threadSort) 62 files,
  913 passed.
- `apps/web` `vitest related --project unit --project unit-compiled` over every changed web and client file: 661 files,
  4,834 passed, 1 skipped, 2 failed; a second `--project unit` run over the cleared seam files and the touched bridges:
  501 files, 3,725 passed, 1 skipped, 1 failed. The only failure in both is
  `src/v1/components/chat/__tests__/visualizeSecurity.test.ts` "joins all visible assistant message segments ...",
  which fails the same way on `origin/goat2` `e181d82dbc` (checked by running it there).
- `NODE_OPTIONS=--max-old-space-size=8192 pnpm -r --workspace-concurrency=1 typecheck`: exit 0 (42 workspace
  typechecks, `apps/web` `tsconfig.json` and `tsconfig.v1.json` and `apps/forge-helper`'s `check-v1` included).
- Review: Codex gpt-6.1-terra, reasoning effort high, read-only, one round: no P0/P1; one P3 (blank line at the end of
  `html-render`) fixed.

NOT RUN: GOAT Dev iPhone simulator boot and `expo export` (no `apps/mobile` file changed; the phone keeps its
`@goat/shared` and `@goat/client-runtime` paths through the re-exports, and the `apps/mobile` typecheck above passed);
full `apps/web` unit suite beyond the related tests; Playwright e2e; cross-platform full CI. The `scripts/ratchets.json`
ceiling for `v1-seam-pkg-v1-imports` stays at 201 (out of this lane's scope).

# Desktop thread UI verification

GOAT 2 base `91612e634617`. GOAT 1 references use `origin/dev` at `aff016ec4486` in the GOAT 1 checkout.

| Row group | Desktop finding | GOAT 1 reference |
| --- | --- | --- |
| Delete confirmation and recovery | Skip. Thread and sidebar actions pass host status and owning machine to the prompt. Only explicit local soft delete promises seven days. Disabled means permanent, unknown means possible permanent deletion, and remote recovery is conditional on the owning host. The host uses the reported setting in its delete path. See `threads/threadConfirmations.ts:60`, `threads/ThreadMode.tsx:608`, `v1/seam/hooks/useThreadActionMenu.ts:324` under `apps/web/src`. | `apps/web/src/hooks/useThreadActionMenu.ts:365` warns of permanent deletion. |
| Composer triggers in code | Slice 2. Formatted ProseMirror blocks and marks already suppress triggers. Literal Markdown in plain text and unfinished Markdown in the rich editor require a text-context check before opening the menu. | `packages/shared/src/composerTrigger.ts:109` detects text triggers. |
| Details placement and density | Skip. The preview stack observes the portaled positioner. The component tests move it independently of the card and check a panel with 14 launched children and zero allowed apps. | `apps/web/src/components/chat/ThreadDetailsCard.tsx:136` observes content resize. `ThreadRelationshipsControl.tsx:213` expands launched threads. Empty app grants appear in Settings at `apps/web/src/components/settings/ComputerUseSettings.tsx:222`. |
| Sidebar worktrees and machine color | Skip. `v1/seam/goat2/sidebar/cardShell.ts:354` projects the checkout path and `ThreadSidebarList.tsx:694` passes the environment hue. The rendered row test counts one worktree marker and two distinct remote globe hues. | `apps/web/src/components/sidebar/SidebarThreadRow.tsx:1254` shows the worktree indicator. `apps/web/src/components/Sidebar.logic.ts:100` selects an environment hue. |
| Cross-machine launch fold | Skip. The existing Chromium sidebar test expands 12 launched threads across two machines. A separate Chromium probe started with an idle, seen launcher outside Priority and sent two remote approval cards naming the launcher by node ID. Priority then showed the launcher with a collapsed “2 threads” row. Expanding revealed both named machines. This exercised the web subscription with a fake host. The host must deliver launcher lineage and the matching parent card. | `packages/client-runtime/src/state/launchFold.ts:87` resolves the scoped launcher and `:217` folds child activity into the parent rank. |
| Goal, interrupt and start-hold banners | Skip. Browser tests cover goal actions, Stopping, and host-backed start-hold and run-stop states across reconnect, including Stop that turn. | `apps/web/src/components/chat/ThreadActivityBanners.tsx:101` and `:144` construct goal and start-hold items. |

## Base checks

- `pnpm --filter @goat2/web exec vitest run --project unit threadConfirmations.test remoteThreadOps.test composerTriggers.test DetailsPanelFoldedSections.test PreviewSessionStackSurface.test subagentVsLaunchFold.test ThreadComposerBannerStack.test threadComposerBanners.test` passed 56 tests across eight files.
- `pnpm --filter @goat2/web exec playwright test sidebar-child-rows-v1.spec.ts --workers=1` passed in Chromium. `pnpm --filter @goat2/web exec vitest run --project browser ComposerStatusBanners.browser.test` passed all seven browser tests.
- Live two-machine transport and manual packaged-app resize were outside these web checks.
- Two additional suites (`ArchivedThreadsPage.test.tsx` and `cardShell.test.ts`) passed 26 tests covering the archived shelf and machine-scoped card projection.

## Slice 2 — composer triggers

Both plain and rich composer screen tests reproduced a menu opening after an unfinished inline code delimiter. The fix checks literal Markdown only after finding a trigger candidate. It ignores the contents of already formatted code when checking subsequent prose. Rendered tests exercise @, $, # and / inside code and after closing or escaping delimiters.

Chromium reproduced the file menu over an unfinished code example with the base trigger engine. With the fix, the same file query opened the menu in prose and left the composer unobstructed inside code. Checked at 700 × 800 and 1440 × 800 in light and dark mode. The implementation adds no visible strings.

The first composer fix landed in `5a897dfcf896`. Its light review found a list-specific case: leaving a list containing an unclosed fence still suppressed suggestions in the next prose line. The screen regression failed in both editor modes before the follow-up. It passes after tracking each enclosing list and quote. The two focused suites pass all 28 tests, including the new cases. In Chromium the file menu reappears on the first unindented prose line at the four sizes/theme combinations above.

## Nightly browser hibernation follow-up

Base `be0cc8fc17a` reproduced both reported failures. `8774d6ecdb5` deliberately changed the GOAT 2 warm budget to eight guests and the idle timeout to four minutes. A fourteen-guest screen should evict six. The screen also exposed a real scheduling bug with ten guests. The host still waited for more than twelve guests before scheduling the end of the one-minute request grace period. The new ten-guest case observed zero evictions when two were due. The deadline now uses the same cap as the selection code. Both the ten- and fourteen-guest cases verify which eight guests stay mounted and that evicted tabs keep their URLs.

The same commit discarded saved zoom, mute and color scheme on final guest lease release, including temporary hibernation. The renderer now retains those settings for remount, applies mute via the desktop bridge, and forgets the snapshot on restoration or permanent closure. Tests cover closing a hibernated surface and reusing its ID. The old mute assertion inspected an argument the production preload never forwards. The new assertion observes the actual mute operation for the restored tab.

GOAT 1 `origin/dev` at `aff016ec4486` mounts the selected sessions in `apps/web/src/browser/ElectronBrowserHost.tsx:253` and closes a final lease in `apps/web/src/browser/desktopTabLifetime.ts:68`. Its preload forwards zoom and color scheme on creation in `apps/desktop/src/preload.ts:548`, while `apps/desktop/src/preview/Manager.ts:1516` creates a tab unmuted. The two later shortcut commits, `3b30d09068b` and `a63ad1a9159`, only changed forwarded shortcuts in this folder.

# Project names on worktree threads

## Goal and baseline

On 2026-12-15 the owner reported a sidebar row showing the repository name while its hover card showed a UUID. Reproduced in Chromium on `7b374dbc37a77588134af85583d6bf18438f39e9` with a relayed card, an unavailable project and a managed worktree. The same screenshot showed the UUID in the open local thread's breadcrumb and subtitle.

There were two sources of UUIDs. The row subtitle read the last segment of the project workspace. The hover card consumed a display name whose fallback was also the shell's project key. For an unmatched peer this could be an opaque project ID even when the folder was correct. Independently, a worktree used as the cwd could itself end in a UUID or generated branch name. In GOAT 1 at `916b5ccc1b2`, `apps/web/src/components/Sidebar.tsx:2829-2836` looks up a scoped group name, `apps/web/src/components/sidebar/SidebarThreadRow.tsx:1425` shows the folder, and `apps/web/src/components/ThreadStatusIndicators.tsx:603-606` displays the worktree leaf with the branch.

## Audit and decisions

Inspected card, project, checkout and workspace fields, path splitting, basename and display helper callers, and their consumers. References below use the baseline unless marked as new.

| Surface | Finding and action |
| --- | --- |
| Host | `crates/goat2-host-core/src/core/repository_keys.rs:79-95,206-217` publishes the checkout and repository key. `crates/goat2-host-projects/src/projects/service/commit.rs:129-163` follows linked checkouts through Git metadata. `crates/goat2-host-worktree/src/worktree/create.rs:329-354` places the generated folder below its repository. No host, storage or wire change. |
| Shared clients | New display helpers in `packages/contracts-rs/src/folderPlacement.ts` prefer a human title, then the main checkout, workspace and repository folder. They handle both separators, GOAT, Nightly and T3 layouts. A UUID without usable context does not become a title. `packages/goat2-client/runtime/goat2/folderPlacement.ts` forwards the helpers. `packages/client-runtime/src/goat2/shellProjection.ts:481-504` keeps real roots and folder IDs intact. |
| Sidebar and search | `apps/web/src/sidebar/ThreadSidebarList.tsx:159-165,236-241` and `cardShell.ts:157-163,415` mixed IDs and labels. Split them for rows, search, hover, accessible names, top sections and archived rows. `ThreadSidebarProjectsView.tsx:501-515` uses the new placement title. Keep grouping, scope, copy-path and remote identity matching unchanged. The indicator still shows the branch. |
| Header and desktop | `apps/web/src/threads/threadProject.ts:7-13` used the cwd leaf. The main header and both popouts now use the owning host's project feed. `apps/web/src/desktop/trayMenuFeed.ts:254` shares the fallback. The desktop process consumes the prepared menu. The inspector's run context, open-in-editor controls, workspace setup and recovery describe actual paths. |
| Inbox and Fleet | `apps/web/src/inbox/InboxDecisionDetail.tsx:143-144` used a basename for the selected approval, question or decision. The Waiting rows carry title, machine and summary. Preserve the actual cwd for action bodies. `apps/web/src/fleet/FleetMachineSessionsPanel.tsx:176-188` exposed two path segments. Keep ordinary locations unchanged. |
| Palette, mentions, archive | `apps/web/src/state/entities.ts:116-125` used the synthetic key as a title. `composer/composerUnifiedMentions.ts:513` used the writable leaf. `settings/ArchivedThreadsPage.tsx:39-43` fell back to an ID or leaf. Resolve only names. Retain thread keys, folder keys, full paths and machine qualifiers. |
| Bots, workers, tasks and routines | The coding fold takes the project map in `apps/web/src/threads/thread-mode/sidebarCards.tsx:11-14`. Normalize folder-derived titles there. Bot Home, TurnThreadCards and worker steps use thread or machine names and actual file paths. `bot-home/WorkerPanel.tsx:455` passes a cwd for actions. `settings/routines/hostAdapter.ts:165` reads the supplied routine title field. No Markdown, task execution or rail changes. |
| Mobile | `apps/mobile/src/features/threads/thread-list-v2-label.ts:3-21` now uses the shared folder label for row origin and screen readers. Branch, icon layout and picker routing are unchanged. Decisions use the shell and retain workspace paths for question actions. |
| Pull requests and terminals | `packages/client-runtime/src/goat2/prMethods.ts:226,940,1027,1059,1073` exposed leaves or IDs in list, detail and failure labels. Use the recorded card or repository slug and keep command cwd unchanged. Terminal session titles, launch locations, file trees and diff paths describe real filesystem locations, including changes of directory inside a session. They are not thread project names. |

## Verification

Initial code commit `0cecc992ba25983917c58dc88ff6904eddf1c79a` on `goat/b6663606`. The PR records the final head including this log and its exact-head checks.

- Observed red on the baseline for the header, tooltip, worktree indicator, palette, archive, project bucket, mobile row and shell projection. Also reproduced the independent Inbox and Fleet failures before changing those components. Chromium ran against the repository's fake host. The screenshots use seeded data.
- Gate D-1 independent review reported zero P0 and zero P1. Added failing cases for its three P2 findings and fixed the Nightly directory, stale generated title and missing-root PR error. The targeted recheck passed 13 Web and 21 PR tests.
- The review of `f24afefdd48640e7f81123deba12d4deec099ea3` identified a machine-selection collision and inconsistent snapshot and live titles. A failing mobile test confirmed the first worktree could win over the intended checkout. Keep original titles in both shell streams and normalize at `packages/client-runtime/src/state/models.ts` in `scopeProject`. The machine picker and destination matcher use the preserved source title. A regression checks both destination and machine availability.
- The mobile Inbox DOM suite failed to load Expo Crypto even with the baseline mobile and package trees. The fixture now supplies an empty bot roster. All 68 Inbox assertions ran and passed.
- Observed the host checkout test pass. Ratchets measured 91,483 host-core lines against 91,495. No ratchet or asset budget changed.
- NOT RUN: Release Hermes iOS Simulator (delegated to thr_9e715430). The originating team will attach the paired device capture from the pushed head.
- NOT RUN: merge and opt-in CI labels, excluded by the owner.

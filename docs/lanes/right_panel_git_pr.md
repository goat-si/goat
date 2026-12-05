# Lane goat2_right_panel_git_pr: right panel Git and PR management (GOAT 1 parity)

Owner report 2026-12-04 18:07 KST: in the desktop thread details card (≡, Version Control) Git/PR management "does
almost nothing": "Pull is unavailable on this host. Use a terminal.", Commit/Push/Create PR rows with no real flow,
"0 changes +0 -0" with no file list, no diff, no PR panel. Owner: bring it from GOAT 1.

Refs: GOAT 1 `916b5ccc1b2` (repo pin; `origin/dev` `064e2b2814d` where noted), GOAT 2 `origin/goat2` `3e3508b787`.
Parallel lanes: **cc-08** (`goat2_git_sync_wire`, not landed) owns the `git_pull` frame + host/web/mobile pull wiring,
commit/branch/PR text generation, partial-file commit and push-destination safety (`crates/goat2-host-forge/src/forge/git_actions*`).
**cc-07** (`goat2_pr_host_methods`, reads landed as `9f333005c4`) owns PR host methods: timeline/diff/file contents
wiring, writes (merge, ready, draft, close, reopen, review, comment, reply, resolve, reaction, reviewers, labels, title/body),
checkout, `prMethods.reads.ts`/`writes.ts` registration and the host capability.
Evidence: three read-only terra xhigh audits (2026-12-04) plus lane checks; all GOAT 2 claims are source reads, not live runs.

## Root causes of the owner's report

1. **Invented layout.** `goat2_git_sync_header` (`d5b9ec0848`) made the details card pass `presentation="menu"`
   (`apps/web/src/v1/seam/goat2/details/V1ThreadDetailsPopover.tsx:194`), which renders "Branch:", "N ahead · N behind",
   a permanent Pull row and one row per menu item (`forge/V1GitActionsControl.tsx:505-523`) plus "N changes +x −y" from the
   working tree only (`:678-690`). GOAT 1's card renders the branch selector, then the split quick-action button with its
   chevron menu, the "Changes (Uncommitted | vs base) +x −y" row and the PR row (v1 `components/chat/ThreadDetailsPanel.tsx:218-246`,
   `components/GitActionsControl.tsx:943-1104`, `components/ChangesAction.tsx:13-70`). A thread whose work is committed
   therefore reads "0 changes +0 −0", Commit is disabled (nothing to commit) and the rows look dead.
2. **Changes row compares the wrong thing.** v1 picks the branch comparison first, then the working tree
   (v1 `GitActionsControl.logic.ts:552-600` `resolveChangesTotals`, branch preview from the Diff panel). GOAT 2 has no
   `branchChanges` on `GitStatusResult` (`crates/goat2-contracts/src/forge.rs:447`) and the row never asks the branch
   `vcs_diff` scope the host already serves (`crates/goat2-host-checkpoint/src/checkpoint/mod.rs:1334,2249`).
3. **Pull is not wired** (`forge/gitActions.logic.ts:121,214`, `V1GitActionsControl.tsx:502`): cc-08.
4. **Remote threads are blocked in the web only.** The card replaces the whole section with "Version control on <machine>
   isn't available yet" (`V1ThreadDetailsPopover.tsx:189`), although the host forwards GitStatus, GitRunAction,
   branch create/checkout/delete, ListRefs, VcsDiff/VcsPatch, ForgeProviders, PR list/get/subscribe and thread PR
   link/unlink to the owner machine (`crates/goat2-host-peer/src/remote_panel.rs:66-137`) and the forge port already
   resolves the card's machine (`forge/forgePort.ts:59-75`).
5. **PR panel is a shell.** Timeline shows only "opened"/"updated", Code only counts and "Open in Changes", no
   merge/ready/close/review/comment (`forge/V1PullRequestDetailSurface.tsx:371-413`, `V1PullRequestDetailHeader.tsx:233`,
   `rightPanel/V1ThreadRightPanel.tsx:783`): cc-07 host methods first.

## Gap table

Owner: **done** = works from the desktop panel in source (live check pending), **this lane**, **cc-07**, **cc-08**,
**host gap** = needs host/contract work nobody owns yet (lane may take it later as a Rust slice to Desk A).

| # | Capability | GOAT 1 (@916b5ccc1b2) | GOAT 2 web | GOAT 2 host/contract | Owner |
|---|---|---|---|---|---|
| 1 | Details-card layout: branch selector, split quick action + chevron menu, Changes row, PR row | `chat/ThreadDetailsPanel.tsx:218-246`, `GitActionsControl.tsx:943-1104` | `details/V1ThreadDetailsPopover.tsx:194` passes `presentation="menu"`; `forge/V1GitActionsControl.tsx:505-523` invented rows; split control exists unused at `:526` | GitStatus/GitRunAction `crates/goat2-contracts/src/subscribe.rs:2214,2247` | **done** (S1 `30e1853e7af`) |
| 2 | Changes row "Changes (Uncommitted / vs base) +x −y" + breakdown tooltip | `ChangesAction.tsx:13-70`, `GitActionsControl.logic.ts:552-600` | `V1GitActionsControl.tsx:678-690` working tree only; `V1GitActionControlsParts.tsx:54` | branch `vcs_diff` served `checkpoint/mod.rs:1334,2249`; no `branchChanges` in `forge.rs:447` | **this lane** (S1, web from branch `vcs_diff`); `branchChanges` on status = host gap |
| 3 | Open Changes from the row | `ChangesAction.tsx:24` | `V1ThreadDetailsPopover.tsx:198` → `V1ThreadRightPanel.tsx:742` | — | done; S1 aligns the opened scope with the row (`changes/V1ChangesSurface.tsx:75,345`) |
| 4 | Changes tab: file tree, per-file diffs, scopes Uncommitted/Staged/Unstaged/Branch/Turn | `DiffPanel.tsx:649-660,1114,1182` | `v1/components/DiffPanel.tsx:704-712,1159,1281`, `seam/state/review.ts:175,194` | `checkpoint/mod.rs:1309-1343,2187-2249`, `capture.rs:207,320,342` | done in source; S1 adds a screen test of the file list from the card |
| 5 | Untracked files' line counts in status | GOAT 1 also shows +0 -0 for untracked files in the commit dialog: status puts them in changedFilesWithoutNumstat as 0/0 (`apps/server/src/vcs/GitVcsDriverCore.ts:1611,1640,1724-1726`), the dialog renders them as-is (`GitActionsControl.tsx:1213-1235`); untracked lines count only in the Changes vs base totals | shows +0 −0 | `git_actions.rs:728` inserts (0,0) | **matches GOAT 1, no change** (verified by cc-08 and this lane 2026-12-05); untracked lines in the Changes row come from branch `vcs_diff` (S1). Counting them in the dialog would be a new owner-decided improvement needing a bounded untracked review index |
| 6 | Expand unchanged context in a diff | `DiffPanel.tsx:335,1178` | `DiffPanel.tsx:380` loader `undefined` | no `VcsDiffFileContents` frame (backlog P1 "Diff panel cannot expand") | **goat2_git_live_refresh** (thr_ce1bbc0452df4963a6e817fac6383fca) |
| 7 | Copy path / open in editor / line review comments | `DiffPanel.tsx:553,1094,1114` | `DiffPanel.tsx:590,1191,1212`, `changes/threadReviewComments.tsx:18,35` | — | done in source |
| 8 | Stage / unstage / discard file | none (Staged/Unstaged are view scopes, `DiffPanel.tsx:656`) | none | none | not a v1 feature; no work unless the owner asks |
| 9 | Commit dialog: message, selected files, commit on new branch | `GitActionsControl.tsx:1106-1282` | `V1GitActionsControl.tsx:741,841,891`, paths sent `:455` | `subscribe.rs:2247`, `git_actions.rs:983` | done (dialog); generated message + partial safety **cc-08** |
| 10 | Default-branch confirmation / feature branch | `GitActionsControl.tsx:1291-1335` | `V1GitActionsControl.tsx:368,921` | `feature_branch` `subscribe.rs:2260` | done in source; branch name generation **cc-08** |
| 11 | Push, Create PR (title, body, draft) | `GitActionsControl.tsx:623,821,1106` | `V1GitActionsControl.tsx:451,468,473`; opens PR panel on result `:400` | `commands.rs:6460-6503`, `git_actions.rs:1563,1847` | done (flow); PR text + push destination safety **cc-08** |
| 12 | Pull (ff-only) | `GitActionsControl.tsx:313,623-660` (`useVcsPullAction`) | `gitActions.logic.ts:121,214`, `V1GitActionsControl.tsx:502` | none on goat2; `GitPull` on `goat2_git_sync_wire` | **cc-08** |
| 13 | Ahead/behind, behind warning | `GitActionsControl.tsx:737,871` | `V1GitActionsControl.tsx:506` | `git_actions.rs:612,771` | **this lane** (S1: v1 presentation, quick action + "Behind upstream" hint) |
| 14 | Background fetch, live status/diff refresh | `apps/server/src/vcs/VcsStatusBroadcaster.ts`, `DiffPanel.tsx:278` | `forge/forgePort.ts:125`, `V1ChangesSurface.tsx:109` | non-recursive watch `goat2-host-assets/src/files/watch.rs:137`; no status broadcaster | **goat2_git_live_refresh** |
| 15 | Inline progress, hook output | `GitActionsControl.tsx:364,943,1041` | toasts only `V1GitActionsControl.tsx:386-435` | unary `GitRunAction` | **goat2_git_live_refresh** (progress stream and v1's inline success/progress/elapsed button content, agreed 2026-12-04) |
| 16 | Branch switch / create | `BranchToolbarBranchSelector.tsx:543,616` | same picker; a branch checked out in a sibling worktree moves the thread there, a running thread gets the stop warning (GOAT 1 `BranchToolbarBranchSelector.tsx:200-260,520-600`) | `change_thread_workspace` (local UI: listed same-repo worktree; phone: known workspace; owner refuses peers) | **done** goat2 9d37699aad (train 31b, goat2_rp_worktree_move@d4177a0cc9): picker moves a thread to a sibling worktree (`change_thread_workspace`; local UI: listed same-repo worktree; phone: known workspace; owner refuses peers); remote thread's branch stays read-only (project-bound selector, backlog H8); fix-forward goat2_rp_worktree_move_ff (fs_gate timeout message, bounded record loop, directory check) |
| 17 | Thread card branch after switching | `threadEnvironment.updateMetadata` | seam acknowledges a recorded branch or requests a guarded workspace rebind (row 16) | host records `ThreadCard.workspace.branch` on checkout/create/feature commit | **done** goat2 459fd346d1; fix-forward (deleted subfolder, root-resolution warning, retargeted symlink refused) goat2_rp_card_branch_ff @c65ad8a6d8 READY at Desk A |
| 18 | Delete branch | PR action `pullRequestDetail.logic.ts:1209` | `seam/state/vcs.ts:518` | `subscribe.rs:2385` | done (desktop); PR-panel entry follows cc-07 writes |
| 19 | Publish repository (no remote) | `GitActionsControl.tsx:852,1283`, `PublishRepositoryDialog.tsx` | none | no publish contract | **done** goat2 b978affdb0 (GitHub via gh; after an unknown create outcome it never attaches or pushes to an existing repo; GOAT 1 also offered other providers) |
| 20 | SSH workspace fetch-back | `GitActionsControl.tsx:158,833` | none | v1 SSH environments have no GOAT 2 counterpart (Pen remote threads, row 24) | not applicable |
| 21 | Linked PR rows / chip in the card | `chat/ThreadDetailsThreadPrRows.tsx:31,69` | `V1ThreadPrChip.tsx:201,369,377`, shown only after a good git status `V1ThreadDetailsPopover.tsx:192` | thread PR read/link/unlink `subscribe.rs:2542` | **done** (S1 `30e1853e7af`; without a usable folder: S2) |
| 22 | PR panel: summary, checks, reviewers | `pullRequest/PullRequestDetailPanel.tsx:1518,1660` | `V1PullRequestDetailSurface.tsx:99,137,332` | `PullRequestGet` `subscribe.rs:2503` | done (read) |
| 23 | PR panel: timeline/discussion, Code tab, merge/ready/close, review, comments, open PR as thread | `PullRequestDetailPanel.tsx:1252,1714,1748,1776`, `PullRequestThreadDialog.tsx:130` | `V1PullRequestDetailSurface.tsx:371-413` shells, `V1PullRequestDetailHeader.tsx:233` | reads landed below the wire (`9f333005c4`), wire/writes/checkout pending | **done** goat2 9d37699aad (train 31b, goat2_rp_pr_checkout@57f5c08678 on cc-07's PR host methods): Timeline, Code tab, merge/ready/draft/close/reopen/update branch/delete/revert/auto-merge/approve workflows, title/body, comments, reactions, thread reply/resolve, review drafts + submit, reviewers, labels, Check out / open as thread; host-read gaps: viewed-file marks, labels/reviewer state in detail, viewer login, thread comment paging, non-GitHub pinned reviews, remote worktree checkout, expectedAccountId on checkout/link; i18n of the panel texts: goat2_rp_pr_i18n |
| 24 | Remote thread (owner machine): git status, actions, branches, changes, PR rows | per-environment connection (`ThreadDetailsThreadPrRows.tsx:31`) | `V1ThreadDetailsPopover.tsx:189` blanket "isn't available yet" | forwarded `host-peer/src/remote_panel.rs:66-137`; port resolves machine `forgePort.ts:59-75` | **this lane** (S2); cc-08 pull and cc-07 PR methods need their own forwarding; an outdated owner shows its update message |
| 25 | Phone: git sheet, commit, branches, PR screens | mobile features/threads/git, pull-requests | `GitOverviewSheet.tsx:299` pull off; `prMethods.ts:252` diff/comments/actions forced off | branch create/checkout scoped `source-control:write` (GOAT 1 `clientRpcPermissions.ts:163-164`); delete and worktree create stay desktop-only | pull **cc-08** (done); PR methods **cc-07** (done 9d37699aad); branch create/switch with `source-control:write` (GOAT 1 `clientRpcPermissions.ts:163-164`): **done** goat2 9d37699aad; branch delete and worktree create stay desktop-only |
| 26 | Commit dialog: open a changed file in the editor | `GitActionsControl.tsx:1196-1201` | file rows are labels only (`forge/V1GitActionsControl.tsx` commit dialog) | open-in-editor bridge exists (`v1/components/DiffPanel.tsx:590`) | **this lane** (S4) |
| 27 | Initialize Git in a folder that is not a repository | `GitActionsControl.tsx:928-941` (`initAction`) | "No Git repository" text (`V1GitActionsControl.tsx`) | no `vcs.init` contract (backlog P1 branch-switching row item 4) | **done** goat2 459fd346d1 (git_init frame + Initialize Git row) |

## Slices for this lane

Each slice: red-first browser test at screen level (real `ThreadMode` + fake host, as `details/GitHeader.browser.test.tsx`),
lifted v1 code with `docs/PROVENANCE.md` rows, light check, `scripts/lane-merge.sh` (TS only).

- **S1 Details card = GOAT 1 (rows 1, 2, 3, 13, 15 inline success, 21).** `V1ThreadDetailsPopover.tsx` drops
  `presentation="menu"` and renders v1's order (PR rows when no repo, branch selector, `GitActionsControl` panel);
  Changes row lifts v1 `ChangesAction` + `resolveChangesTotals` fed by the branch `vcs_diff` scope with working-tree
  fallback; the PR chip no longer waits for a successful status. Updates `GitHeader.browser.test.tsx`, which pins the
  invented order. Touches `V1GitActionsControl.tsx` only in the Changes-row hunk; the dead `presentation="menu"`
  block is removed after cc-08's `goat2_git_sync_wire` lands (it edits the same lines).
- **S2 Remote threads (row 24).** The card renders the same controls for `card.machine` threads through the forwarded
  frames, with a screen test over a fake remote card; operations the host does not forward keep a per-control reason.
- **S3 PR panel UI (row 23)** after cc-07's wire lands: Timeline, Code (PR diff), actions, lifted from v1
  `PullRequestDetailPanel.tsx`, behind cc-07's capability.
- Rows 6, 14 and 15 (progress stream) belong to lane goat2_git_live_refresh (coordinator 2026-12-04). Host gaps (rows 2 `branchChanges`, 5, 17, 19, 25 phone policy) are listed for the owner; the lane takes
  them as Rust slices to Desk A only after S1-S3 and only where no other lane claims them.

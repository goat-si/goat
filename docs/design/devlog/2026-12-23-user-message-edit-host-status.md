# User message Edit follows the host status

## Goal

Render-time reads of a `host_status` flag follow the status itself, starting with Edit (the pencil) on a sent message. It
began as the owner's report (JUN, 2026-12-22) that Nightly `20261222.3` showed Fork and Copy but no Edit. That report has
another cause, below, and this change does not resolve it.

## The reported screen

- Observed: the reported message was sent from another machine's GOAT window. The host's remote-call audit holds that
  machine's `ui_thread_control` call within 64 ms of the message, and the same for the thread's last ten user messages.
- Read: in that window the thread is remote, and `branchActions.ts` turns branching off for remote threads
  (`!isRemoteThread`, a decision of `2026-12-16-user-message-edit-fork-restore-v2.md`). Fork and Copy stay. This matches
  the screenshot. The fix is routing the branch commands to the owning machine, which a separate lane carries.
- Ruled out: a message logged as `mode: "steer", startsRun: true` and delivered `as: "turn"` projects as `turn_start` with
  its run id, because `run.started` names it first. It gets Edit. A steer that joins a running turn still gets none.
- Ruled out: the build. The Nightly tag holds the Edit code and its host sends `conversationBranching: true`
  (`crates/goat2-host-ws/src/ws/feeds_status.rs:537`).

## The gap this change closes

Baseline `0d6a765007c` (`goat2`, 2026-12-22).

- Read: `useTimelineBranchController` read `client.conversationBranching()` while subscribed to `client.subscribe`. The flag
  lives in `hostFlags` (`packages/goat2-client/src/hostClient/core.ts:44`), outside the snapshot.
- Observed on the demo host: a status that arrives after mount, or late after a reconnect, leaves Edit hidden until the
  next change on the client.
- Limit: a real host sends `launchPages`, and the client then re-reads its cards on the first status of a connection, which
  notifies `client.subscribe` (`packages/goat2-client/src/hostClient/connection.ts:30`). The reviewer added that flag to the
  demo status and the old code passed. So on a current host the gap is mostly hidden. It shows when the host does not
  serve launch pages or refused them.
- The older tests mocked `conversationBranching` before mount, so none covered the real frame.

## Audit of flags read while rendering

| Place | Before | Now |
|---|---|---|
| `branchActions.ts` conversationBranching | `client.subscribe` | host status |
| `branchActions.ts`, `CheckpointRollbackDialog.tsx` checkpointRestorePlan | not subscribed | host status and card |
| `turnDiffFromHost.ts` checkpointRevertMarkers | not subscribed | host status |
| `BotChatTabs.tsx` botChatTabs | not subscribed | host status |
| `ArchivedThreadsPage.tsx` softDeleteReceipts | not subscribed | host status |
| `useThreadActionMenu.ts` remoteThreadCommands, remoteSideChatFork (palette) | not subscribed | host status |
| `BotChat.tsx` runtime mode, remoteThreadCommands | direct read | the subscribed value the screen already had |

Already right: `InboxDecisionDetail.tsx`, `useDock.tsx`, `AgentDetail.tsx`, `BotInspector.tsx`, `useForkPaletteItems.tsx`,
`remoteThreadCommands.ts`, `composerSkillCatalogFeed.ts`, `settingsScope.tsx` and `remoteCheckpointControls.ts`. Reads inside
event handlers and requests ask the client at that moment and stay as they are.

## Decisions

- One hook, `useHostStatusFlag` (`apps/web/src/host/hostStatusFlag.ts`), reads a flag and follows the status feed.
  `remoteCheckpointControls.ts` drops its private copy of the subscriber.
- `HostClient` still does not notify `subscribe` for a status: that would wake every snapshot reader on each status.
- `useThreadActionMenu.ts` subscribes in place: the frontend layer check allows it no further import from the shell.
- A reconnect clears the flags until the next status. Meanwhile an open editor stays with its typed text while the other
  Edit buttons are disabled, and a rollback dialog that previewed a plan keeps that plan.

## Review

Round 1 (`anthropic/claude-opus-5-6`, high, on `20a55569a8e`): FAIL with one P1 and two P2s.

1. P1, corrected: the entry named the late status as the cause of the report. The section above replaces that.
2. P2, fixed: after a reconnect the rollback dialog could drop from a refused plan to the revert flow and enable Restore.
   Regression in `CheckpointRollbackDialog.plan.test.tsx`, red before the fix.
3. P2, fixed: a reconnect discarded the text typed in an open editor. Regression in
   `userMessageEditHostStatus.browser.test.tsx`, red before the fix.

Round 2 (same reviewer, on `a7155237341`): PASS, no P0 or P1. Its three smaller findings came from this change and are
fixed with regressions, red before each fix. That last step was not reviewed again.

1. P2: "Restore files only" during a reconnect opened a rollback dialog that could not preview. It now waits for the status.
2. P2: a previewed plan was dropped while a full card sync briefly held no card for the thread. It is now kept.
3. P3: an edit closed by a host that does not branch came back on the next drop. It is now cleared.

## Verification Proofs

- Red on the baseline code, green now: three cases of `userMessageEditHostStatus.browser.test.tsx`, the four existing
  screens of `hostStatusFlag.test.tsx`, and `e2e/user-message-edit-host-status.spec.ts` in light and dark.
- On the final code: web typecheck, oxlint on the changed files, `check:ratchets` and `check:frontend` pass. The related
  unit folders pass (3587 of 3587), as do the `src/timeline` browser tests (96 of 96) and the new Playwright spec (2 of 2).
- NOT RUN: the full web suite and the packaged app on a live host.

## Open Gaps

- Edit on a thread of another machine: the separate lane above.
- A rollback dialog opened before the first status still starts on the revert flow, as before, and moves to the plan once
  the status arrives.
- `e2e/conversation-branching.spec.ts` still looks for `data-rewind-branch-trigger` and the dialog the inline editor
  replaced. No source file renders them. Read, not run.

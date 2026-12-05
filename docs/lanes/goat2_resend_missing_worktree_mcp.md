# goat2_resend_missing_worktree_mcp

Owner request 2026-12-05 (~22:30 KST). Rust/contracts lane, full independent review (process, permissions,
mesh control), at most two rounds. Base: goat2_mcp_thread_organize_remote@9d03516433 (rebase onto goat2 after it
lands).

## Problem

A lane's GOAT-managed worktree is removed (scripts/sweep-lane.sh, Storage Cleanup) while the lane thread still has a
message queued or held. The start fails with "engine start failed: spawn codex: the working folder <path> cannot be
used on this machine: No such file or directory (os error 2)" and opens "The engine could not start. Retry or drop?".
Resend failed the same way forever: nothing on the start path restored the worktree, the person's banner Restore
refuses a thread with an open resend (worktree/restore.rs card_is_busy counts open_resends and NeedsYou), and no agent
could answer the prompt (decisions.rs filtered resend holds out; routing.rs never routed them).

## S1: a start restores a missing worktree first

GOAT 1 (916b5ccc1b2) restores a missing managed worktree before every local turn start, in place at the recorded
path: ProviderTurnStartService.ts:532-583 -> goat/prepareTurnWorkspace.ts:27-86 -> goat/restoreThreadWorkspace.ts:176-215,
from the newest cleanup snapshot, else the local branch, else origin/<branch>, else the project base
(RecreateWorktree.ts:47-71,96-169), and tells the thread (prepareTurnWorkspace.ts:90-134, strings in
packages/contracts/src/worktreeRetention.ts:109-152).

GOAT 2 now does the same. The thread actor's maybe_start (core/actor.rs restore_missing_worktree) sees that the
card's recorded worktree folder is missing and the card records a branch, and runs the existing in-place restore
(worktree/restore.rs restore_missing_for_start, the port of those v1 files the banner's Restore already uses) in a
task before it asks for a run slot. The start waits for it (Msg::WorkspaceRecreated). On success the thread gets a
user.notified line with GOAT 1's words ("Recreated the worktree from branch X. Changes that were never committed are
not in it.", "... as it was last pushed ...", "Branch X no longer existed, so GOAT started it again from the
project's base. ...", snapshot); then the engine starts there. Covers both the automatic start and a Resend (a
Resend requeues the held inputs and goes through the same maybe_start).

The start-path restore keeps every guard of the banner's Restore (managed worktrees folder only, exactly
<root>/<repo>/<name>, workspace lease, thread fence, workspace unchanged under the lease, leftover set-aside) and
adds: a symlinked final component is refused, a folder holding other files is refused. It skips only the
person-only busy checks (the actor owns the start) and the idle-session stop (the actor stops its own session when
a restore succeeds).

If the restore fails (not managed, symlink, occupied folder, branch and base both gone, git failure), the start fails
right there without starting the engine (GOAT 1 prepareTurnWorkspace.ts:78-83 returns Failed on a restore error;
review r2 P1: whatever appeared at the path meanwhile is never worked in), and today's Retry or drop opens with the
reason in its context ("GOAT could not restore the missing worktree: ...") and in the run's reason ("the engine was
not started; the missing worktree could not be restored: ..."). It is not retried in a loop; each Resend tries
the restore again. A warm engine session from before the folder went is stopped once the restore ends,
whether it worked or not, so a queued message never runs in a process left in the deleted folder (review r1 P1);
a Stop forgets a failed restore, so the next start restores again (r1 P2).

Decision (coordinator 2026-12-05): reuse the recorded branch at the recorded path, not a new <branch>-fresh-<stamp>.
GOAT 1's automatic path restores in place on the recorded branch; start_fresh (a new branch and folder) is only the
person's explicit "Start in a new worktree" (that is where the -fresh- branch seen on jun's MacBook Pro came from).
In place keeps the thread's branch, path and card record valid and leaves no extra branches behind.

Ownership record: H2 landed (598f9dfd1f, worktree/managed_record.rs) before this lane did. Its record pins a folder by
identity (device, inode, git admin dir), so a recreated folder no longer matched the old record. A successful restore
(the start path and the banner's Restore) now records the restored checkout with managed_record::insert, which drops
the stale record of the removed folder. The card's workspace (path, branch) is unchanged.

Not changed in this slice (follow-up): a NEW send to a thread whose worktree is missing is still refused at admission
(core/commands.rs worktree_missing). GOAT 1 refuses a new send only when the path is unmanaged, the project is gone
or no branch is recorded (goat/WorktreeSendCheck.ts:28-41) and otherwise lets the start restore it. Messages already
queued or held (tonight's case) never pass that check.

## S2: thread.resend over MCP

New path thread.resend {threadId, host?, choice: resend|drop, clientRequestId} (registry.json, hostRoutable, keyed).
It answers only the "The engine could not start. Retry or drop?" hold (actor START_FAILED_SUMMARY): nothing reached
the engine, so resend is safe. A "Not sure a message reached the agent" hold stays with the person
(human_required); no hold answers no_pending_resend.

Authorization:
- This machine: any other thread whose runtime mode is not above the caller's (the local thread.send rule,
  docs/lanes/MCP-T3.md section 1); an outside MCP client within its token's ceiling; never the caller itself.
- With host: the owning machine applies remote_write_target, the remote thread.send rule: the thread's launcher
  (launch binding ceiling), or for a full mesh member any thread at most the caller's runtime mode; a worker member
  only its own launches (not_authorized).
- The ceiling is checked in the target thread's actor (Msg::ResolveWithCeiling), so a runtime-mode change cannot
  race it.
- Idempotent per clientRequestId: locally the MCP key store; on the owning machine the organize receipt store
  (key <peer>:<caller>:resend:<key>, reserved on disk before the change).
- New mesh capability remote_dispatch.resend/1; an older peer answers remote_outdated "Update GOAT 2 on <machine>"
  and is sent nothing.

thread.organize:
- archive (and every organize action) on this machine now reaches the threads the caller launched
  (own_child_or_launch), as thread.interrupt does; before it answered not_your_child.
- archiving drops every open Retry or drop of the thread and of the side chats archived with it (locally, by an
  outside client, and with host), each under the same runtime-mode ceiling as the archive, checked in the
  thread's actor; a mode raised in between leaves the hold for the person (review r1 P1, P2).

GOAT 1 had no agent answer to a failed start: its recovery resend was automatic and bounded
(goat/SelectRecoveryResends.ts:24-37,62-90, at most 3) and its thread.organize was local only
(agentSurface/entries/thread.ts:884-900).

## Verification

See the READY message for the commands and results.

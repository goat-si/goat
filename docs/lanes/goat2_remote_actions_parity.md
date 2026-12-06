# goat2_remote_actions_parity: thread actions on a thread that runs on another machine

Owner report 2026-12-05 15:36 KST: on a thread owned by another machine (mac-studio) `/side` does nothing and the
thread menu shows "Fork thread on mac-studio isn't available yet · Local threads only for now"; Archive is greyed too.
Goal: every action that works on a local thread works on a remote one, run on the machine that owns the thread through
the existing peer forwarding path and its authorization.

Base: origin/goat2 `5d8684b9c0b`. GOAT 1 reference: `~/Developer/goat` at `916b5ccc1b2` (the lane brief names
`~/Developer/goat_v1_ref`, which does not exist on this Mac; the same commit is in `~/Developer/goat`).

## How remote thread actions work today

A client talks to its own host. A thread-scoped frame that carries `machine` is forwarded by that host to the owner on
`/mesh/rpc` as `PeerRpcBody::UiThreadControl` (`crates/goat2-host-peer/src/thread_commands.rs` classifies the frame,
`crates/goat2-host-core/src/core/commands.rs:1611` `is_remote_control`, `crates/goat2-host-core/src/mcp/remote_dispatch.rs:4883`
`ui_thread_control`). The owner closes the accepted fields per frame type (`crates/goat2-host-peer/src/rpc.rs:268`
`deserialize_ui_thread_control`), requires `PeerCapability::ControlThreads` (delete/archive also `ManageThreads`, full
peers only; `remote_dispatch.rs:4390`) and runs the frame as its own command. Clients mirror the list in
`packages/contracts-rs/src/remoteThreadOps.ts` (`REMOTE_THREAD_OPS`): "owner" frames are forwarded once the host
advertises the `since` flag, "unsupported" frames are refused before sending (`apps/web/src/host/client.ts:1680`
`remoteThreadOpBlock`). GOAT 1 has no forwarding: every action is addressed to the thread's own environment
(`apps/web/src/hooks/useThreadActionMenu.ts:152-192`, `useForkThread.ts:80-82,168-170` with `viaHubProxy`,
`components/sideChat/SideChatSurface.tsx:92-105` `createThread({environmentId, sideChatOf: parent.id})`), so in GOAT 1
all of these work on a remote thread.

## Inventory

"Fwd" = the host already forwards the frame to the owner (and under which host status flag).

| # | Action | Where it is blocked or hidden (origin/goat2) | Host path | GOAT 1 | Slice |
|---|---|---|---|---|---|
| 1 | Side chat: `/side`, mod+/, mod+alt+S, header toggle | `apps/web/src/v1/seam/goat2/sideChat/sideChatPort.ts:154` sends `start_thread {sideChatOf}` to THIS host with no `machine` (this host has no such parent: nothing opens); `sideChatShells` (`sideChatPort.ts:109-112`) compares a remote side chat's raw `sideChatOf` with the parent's machine-scoped key | Not forwarded. `execute_remote_start` refuses `side_chat_of` (`commands.rs:4698`); `UiStartRequest` has no side_chat_of (`remote_dispatch.rs:4790`); `rpc.rs:268` allowlist has no `start_thread` | Works: `SideChatSurface.tsx:92-105` creates the side chat in the parent's environment | S2 (Rust+TS, Desk A) |
| 2 | Fork thread / Fork in new worktree (menu, palette, `/fork`) | `sidebar/threadMenu.ts:41-55` (REMOTE_ACTIONS minus FORWARDED_ACTIONS: disabled with `remoteActionDetail`); `hooks/useForkPaletteItems.tsx:57-58,64-66,72`; `threads/ThreadMode.tsx:1588` (`/fork` goes out, `client.ts:1680` refuses: `fork_thread: no("Forking")`) | Not forwarded: `ClientFrame::ForkThread` has no `machine` field (`crates/goat2-contracts/src/subscribe.rs:3649`); `rpc.rs:790` test asserts the owner refuses it | Works: `useForkThread.ts:80-82,101` forks in the thread's environment (hub proxy; "update this server" only when that server lacks forks) | S2 |
| 3 | Archive thread | `threadActionMenu.logic.ts:383-388` disables it while the thread is running, for local and remote alike (v1 `threadActionMenu.logic.ts:383-386`, same rule). No remote gate | Fwd: `archive_thread` under `remoteDeleteArchive` (`thread_commands.rs` DeleteArchive, `ManageThreads` full peers) | Same (disabled while running) | S1 checks it on the remote row (screen test); no code change |
| 4 | Pin / Unpin (menu) | `sidebar/threadMenu.ts:241` `runThreadMenuPick`: `if (card.machine && isRemoteAction(picked)) return` drops the pick for every remote card even when the item is enabled (host forwards it): the click does nothing | Fwd: `pin_thread`/`unpin_thread` under `remoteThreadCommands` | Works | S1 (TS) |
| 5 | Pin / Unpin (shortcuts mod+shift+P) | `ui-state/v1ShortcutsDispatch.ts:296`: refused only when the host lacks `remoteThreadCommands` | Fwd | Works | none (works on a current host) |
| 6 | Mark done / Reopen (menu) | `threadMenu.ts:241` (same dropped pick as #4) | Fwd: `settle_thread`/`unsettle_thread` | Works | S1 |
| 7 | Mark done / Reopen (row button, shortcut) | `sidebar/ThreadSidebarList.tsx:610-614` `refusedRemote` and `v1ShortcutsDispatch.ts:338`: only on a host without `remoteThreadCommands` | Fwd | Works | none |
| 8 | Snooze / Wake / Auto-settle (menu) | `threadMenu.ts:241` (dropped pick) | Fwd: `snooze_thread`, `unsnooze_thread`, `set_auto_settle` | Works | S1 |
| 9 | Rename (menu and inline editor) | `threadMenu.ts:241` drops the menu pick; `ThreadSidebarList.tsx:590,598` refuse a remote row unconditionally (toast "Rename thread on X isn't available yet") | Fwd: `rename_thread` | Works | S1 |
| 10 | Regenerate title (menu) | `threadMenu.ts:241` (dropped pick) | Fwd: `regenerate_thread_title` | Works | S1 |
| 11 | New thread on this branch (menu) | `threadMenu.ts:41` (in REMOTE_ACTIONS, never forwarded: disabled) | A new-thread draft on that machine: `start_thread {machine}` (UiStartThread) already starts threads there | Works (environment-scoped draft) | S3 (TS) |
| 12 | Reorder pinned (drag) | `remoteThreadOps.ts` `reorder_pinned_thread: no(...)`; frame has no `machine` | Not forwarded | Works | S4 (Rust: add to `thread_commands.rs` Command kind + rpc allowlist) |
| 13 | Merge back (fork -> origin) | `merge_back: no("Merging back")` | Not forwarded (frame has no `machine`) | Works | S4 |
| 14 | Workspace status / restore / change / handoff / remove worktree / take over | `get_thread_workspace_status`, `restore_thread_workspace`, `change_thread_workspace`, `handoff_worktree`, `remove_worktree`, `handoff_take_over`: all `no(...)` | Not forwarded | Works | S5 (Rust) |
| 15 | Stop a held Codex turn | `stop_held_turn: no(...)` | Not forwarded | Works | S4 |
| 16 | App views (MCP apps), memory receipts | `mcp_app_request`, `memory_turn_receipt`: `no(...)` | Not forwarded | Works | S6 (Rust) |
| 17 | Computer use app lists / revoke | `list_computer_use_apps`, `list_desktop_apps`, `revoke_computer_use_app`: `no(...)` | Not forwarded; CUA permissions are risky class | Works | S6 (needs its own review; CUA) |
| 18 | Device tab | `apps/web/src/v1/seam/goat2/device/V1DeviceTab.tsx:24-28` notice "Device view for threads on other machines isn't available yet" | No remote device feed | Works (environment device) | S7 (separate design: device frames over the peer link) |
| 19 | Device settings of another machine | `settings.deviceSettings.remoteNotice` (`i18n/translations/en.json:829`) | Settings forwarding exists (`remote_settings.rs`), device settings not in its allowlist | Works | S7 |
| 20 | Open in editor / Reveal in Finder / drag a file, for a remote thread's files | `v1/seam/remoteOpen.ts:45-53`, `v1/seam/fileContextMenu.ts:100-110`, `v1/seam/components/chat/OpenInPicker.logic.ts:20-41`, `goat2/files/V1FilesSurface.tsx:169-174`, `goat2/forge/V1GitActionControlsParts.tsx:170` | Local desktop opens a path that only exists on the other machine | GOAT 1 opens remote-capable editors only (`remoteOpen.ts:195` REMOTE_CAPABLE_EDITOR_IDS, VS Code Remote SSH) | S8 (lift v1 remote-capable editor list) |
| 21 | Project scripts on a remote thread | `goat2/terminal/projectScripts.tsx:31,70,129` hide them (no project read for the other machine) | Terminal is forwarded (panels); project list of the other machine is `get_machine_new_thread_options` | Works | S8 |
| 22 | Composer: file search and skills for a remote NEW-THREAD draft | `goat2/composer/useComposerTriggerSources.ts:849-851` (`remoteSurfaceMessage("File search"/"Skills")`) | Remote thread skills are forwarded (`remoteSkills`); a draft has no thread yet | Works | S8 |
| 23 | Composer: pull request search on another machine | `useComposerPullRequestSource.ts:295-296` `composer.pr.remoteUnavailable`: only when the owner is too old (`errorCategory === "remoteOutdated"`) | Fwd: `pull_request_list` (panels) | Works | none |
| 24 | Version control panel for a remote new-thread draft | `goat2/forge/V1GitActionsControl.tsx:117-119` `RemoteSurfaceNotice "Version control"` | Git panels forward for a thread, not for a draft without a thread | Works | S8 |
| 25 | Model / mode change, queue edits | `ThreadMode.tsx:1020,1496` and the model chip lock: only on a host without `remoteThreadCommands` | Fwd | Works | none |
| 26 | Bot composer side chat | `App.tsx:1096` `sideChatAvailable: false` is the bot home composer (bots have no side chat on any machine) | n/a | Same | not a remote block |
| 27 | Resend hold on a remote thread ("The engine could not start. Retry or drop?" / "Not sure a message reached the agent") | Coordinator report 2026-12-05 (Desk B on macmini, no Retry/Drop on this Mac). At goat2 `70683cd5635` + this branch the hold reaches the remote view and the dock offers Resend/Drop, answered on the owner: two-host test `remote_thread_view.rs a_remote_thread_s_resend_hold_reaches_the_view_and_is_answered_on_its_machine`, screen test `apps/web/src/threads/remoteResendHold.component.test.tsx` (both green on the current code, kept as regression tests; the stranded case most likely ran an older build on one side) | Fwd: `resolve_request` (Control kind, `ui_thread_control/1`) | The person answers (v1 has no agent answer for it) | S2 (tests) |
| 28 | An agent answering a resend hold (`thread.resend {threadId, host, action}`) | **Superseded 2026-12-05 ~22:30 KST (owner):** the coordinator must be able to answer Resend/Drop over MCP, also remotely via `host`, and Resend recreates a removed managed worktree. The earlier "keep O-2, only a person answers" (coordinator decision A) no longer holds. Built by lane `goat2_resend_missing_worktree_mcp` (cc-15, [thread](goat-thread://v1/thr_14ece010057746efbace98e16616119c)) | being built there | none | lane goat2_resend_missing_worktree_mcp |

Phones: the phone policy (`crates/goat2-host-ws/src/ws/phone.rs:852-859`) already lets `orchestration:operate` phones send
`StartThread` and `ForkThread` (and rename/pin/settle of remote threads through their host). S2 forwards fork and
side-chat start of a remote thread under the same scope, so a phone that can already rename or send to a remote thread
can also fork it or open a side chat on it. No new scope; the peer side still requires `ControlThreads` (workers and
full peers; phones and voters never).

## Status

- S1 LANDED `0523c218086`: inventory; remote menu Pin/Unpin, Mark done/Reopen, Snooze/Wake, Auto-settle, Rename (menu and
  inline), Regenerate title run on the owning machine.
- S2+S4 LANDED `89c9d3c0573` (Desk B train 35, one squash): `/side` and Fork (peer cap `ui_thread_control.side_chat_fork/1`,
  host status `remoteSideChatFork`, durable peer-scoped side chat start receipts); pinned reorder and held Codex turn Stop
  (`ui_thread_control.more_commands/1`, host status `remoteMoreThreadCommands`); resend-hold-on-remote regression tests
  (rows 27-28: the person path already worked). The decision to keep agents off resend holds (coordinator decision A,
  owner rule O-2) is superseded: see row 28. Linux post-merge on lidge green (contracts 591, host-peer 21, host remote tests 55, host-core lib 851).
- S3 LANDED `78fc86c90e5`: New thread on <branch> opens the draft on the thread's machine, project, branch and worktree.
- S5 LANDED `a8a7b53c3fb`: a pinned drag across machines writes nothing when a remote pin is not forwarded (GOAT 1
  checkThreadOperations); side chat update notice and the toast in the 9-language catalog.
- S6 (test-only): a remote thread's held Codex turn is stopped on its machine (two-host test), READY at Desk B.

## Next-wave queue (owner wind-down 2026-12-05)

Each is its own slice through the same peer forwarding path and authorization (`thread_commands.rs` kind + closed
allowlist in `rpc.rs` + a peer cap + a host status flag + `REMOTE_THREAD_OPS` owner entry), with a two-host host test and a
screen test, full review for the Rust/contract part.

1. **Worktree and workspace actions** (rows 14): `get_thread_workspace_status`, `restore_thread_workspace`,
   `change_thread_workspace`, `handoff_worktree`, `remove_worktree`, `handoff_take_over`. Frames need `machine`; the
   destructive ones (remove worktree, take over) need an owner-trust decision like delete/archive (`ManageThreads`).
2. **Merge back and app views / memory receipts** (rows 13, 16): `merge_back` (MCP only today, no person control),
   `mcp_app_request`, `memory_turn_receipt`.
3. **Computer use app lists** (row 17): `list_computer_use_apps`, `list_desktop_apps`, `revoke_computer_use_app` for
   a remote thread; CUA permissions are risky class (own review).
4. **Device view and device settings of another machine** (rows 18-19): needs device frames over the peer link and the
   device settings in `remote_settings.rs`'s allowlist.
5. **Open in editor, project scripts and new-thread draft panels for another machine** (rows 20-22, 24): lift GOAT 1's
   remote-capable editor list (`remoteOpen.ts:195` REMOTE_CAPABLE_EDITOR_IDS), project scripts through the forwarded
   terminal, file search / skills / version control for a remote draft.
6. **Fix-forward P2s noted in review, not yet done:** an owner reopen test for the side chat start receipt (S2 R2 P2: the
   test shows the persisted peer-scoped receipt, not an in-process owner restart); a pinned drag that passes the check but
   meets an offline owner midway still stops after earlier writes (S4 P2, partial-write recovery).

## Wave 2 delivery roadmap

Land each row through Desk B on `goat2_remote_actions_parity_w2_s<N>`, in order.

| Slice | Owner-side work | Acceptance evidence |
|---|---|---|
| S1 | Route workspace status, restore, change and worktree handoff through thread control. Move change off the panel refusal while preserving phone workspace restrictions. Share the MCP worktree handoff implementation with the person command and keep the agent's full-access and live-run checks. | Start with the failing person handoff. Exercise all four controls with two hosts and a screen, including a stale workspace and an older owner receiving zero commands. |
| S2 | Forward removal by thread ID. Require ManageThreads before owner execution and verify the managed record against the actual worktree at removal. Preserve local path removal. | Test trusted removal, worker refusal, unowned or replaced directories, old peers, and the screen action. |
| S3 | Give a fork a person control to merge into its origin. Forward merge and memory receipts to the thread owner. Check origin identity and incarnation before accepting a merge. Preserve request-key replay and read freshness. | Exercise the person control and receipt calls, including colliding local IDs, failed lineage checks and older peers. |
| S4 | Reopen the side-chat owner from its persisted data and retry the peer request. Reconcile partly applied pinned reorders against authoritative card state and provide a retry for remaining writes. | Two-host restart/replay with the same and conflicting keys. Screen drag with one successful write followed by an offline or uncertain owner, then reconnect and recover. |

S1–S3 each need a closed per-operation RPC field list, negotiated peer capability, host flag and client owner entry. Each slice needs GOAT 1 file and line references, red-first tests and independent review on the head integrated with current goat2.

GOAT 1 at `916b5ccc1b2` looks up and restores the thread’s workspace in its own environment
(`apps/server/src/orchestration-v2/goat/ThreadWorkspaceService.ts:192–236,394–446`).
Workspace changes carry the expected branch and path (`packages/contracts/src/orchestrationV2.ts:3032–3041`).
Handoff accepts a branch and optional setup and continuation inputs (`packages/contracts/src/worktreeMcp.ts:7–31`).
The owner records the workspace and continuation, then reports setup and continuation outcomes
(`apps/server/src/mcp/WorktreeMcpService.ts:281–318,337–392`).

**Open item (coordinator decision, 2026-12-05).** Browser/desktop owners P3-B/P3-U own `handoff_take_over`. The host validates a screen handoff request and returns `not_available` until the screen owner is wired. Wave 2 S2 covers worktree removal only.

**Open item (P3-R).** Wave 2 defers `mcp_app_request`. In the production Rust host at `99a6882cc93`, `core/commands.rs` classifies the frame, and host-ws has no handler for its tool, resource or context operations. Remote app views depend on that local backend.

**Open item (handoff setup output).** GOAT 1 returns a live terminal ID for a started setup script (`packages/contracts/src/worktreeMcp.ts:34–38`). Wave 2 uses the GOAT 2 approved setup runner and reports completion with exit status and a short output tail, or a background start. Attaching that output to a terminal view is deferred.


GOAT 1 resolves a removal by thread ID to that thread’s worktree, refuses unmanaged checkouts, and rereads repository facts while holding removal leases
(`apps/server/src/mcp/WorktreeInventoryService.ts:756–773,795–799,642–673` at `916b5ccc1b2`).
For a remote removal, GOAT 2 also requires ManageThreads on the owner and checks its managed record against the checkout identity. Only owners with Unix managed-record identity support advertise the removal capability. A Windows client can forward a request to a capable owner.

**S1 review follow-ups.** Preserve the person’s handoff request key and recovery feedback if its reply is lost after binding. Extend managed-record recovery at lease acquisition to MCP-initiated handoffs. The person’s handoff has the durable recovery path from S1.

**Open item (remote branch deletion).** Remote removal can remove a verified GOAT-managed checkout while keeping its branch. Requests setting `deleteBranch` or `deleteUnsavedBranch` to true are refused before mutation with `remote_branch_delete_unsupported`. A later change needs a way to protect a branch against both an advancing ref and a concurrent checkout in another Git process. Local branch removal retains its existing behavior.

GOAT 1’s thread relationships control sends the source, target, and eligible run in the thread’s environment (`apps/web/src/components/chat/ThreadRelationshipsControl.tsx:542–559` at `916b5ccc1b2`). The owner refuses a target other than the fork’s parent (`apps/server/src/orchestration-v2/Orchestrator.ts:3991–4042`). Turn memory receipts are authorized, then read by thread, run, and memory space (`apps/server/src/memory/TurnMemoryReceipts.ts:68–81`).

## Night handoff

Desk B has S2 carrying S1, followed by S3. The verified implementation heads are `goat2_remote_actions_parity_w2_s1@46f33f044275`, `goat2_remote_actions_parity_w2_s2@28f432ab69c4` and `goat2_remote_actions_parity_w2_s3@7b297ec06acf`. Squash SHAs were pending at handoff. The separate Slack phone-seam correction landed at `f28b4e846cd`.

### Open after S3

- **S4 — side-chat receipt recovery.** Reopen the owning host on the same scratch data directory after releasing its streams, store and router. Retry the same peer request and verify the same side chat and card count. Changed arguments must conflict; another peer must retain its own key namespace.
- **S4 — partial pinned reorder.** A multi-row drag can apply an earlier assignment before another owner goes offline. The baseline component test reproduced the partial write and absence of a recovery action. Preserve the intended order and uncertain assignments through reconnect, recheck current owner state before retrying, and leave concurrent edits intact. GOAT 1 checks permissions before the drag and stops sequential writes on failure (`apps/web/src/components/Sidebar.tsx:678–688,1834–1842,1921–1936` at `916b5ccc1b2`).
- **Projected fork-history fixture.** Exercise the real history projection with machine-qualified source rows and colliding local IDs while displaying the owner’s memory receipt. S3’s screen tests use constructed projected rows.
- **Paired-phone memory receipts.** The client-runtime understands the new owner capability, but the current phone socket still denies `MemoryTurnReceipt`. Enabling it needs an explicit phone-scope decision and a phone admission test.
- **S2 verification follow-ups.** Exercise cancellation during the pending-receipt write and enter removal through the containing thread details screen. The current browser test drives the removal control directly. Non-Unix owners still need a supported managed-record identity before they can advertise removal.

The coordinator deferred S4 at wind-down. S4 has baseline evidence only. The S1 recovery follow-ups and deferred branch deletion, screen takeover, MCP app backend and terminal attachment remain as recorded above.

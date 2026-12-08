# Remote Pen 2 panel surfaces: unwired audit and Cycle 1 checkpoint controls

## Goal
A thread that runs on another machine (Pen 2) offers every panel and feature the connected host already forwards to
that machine, on Desktop, Web and Mobile. This entry maps nine surfaces (Terminal, Files, Diff/Git, Artifacts and
visuals, Pull requests, Decisions and secret handoff, Voice and media, Memory receipts, Side chat and subagents) and
records Cycle 1, which removes the stale web gates on checkpoint Restore/Undo and Turn Fork into a new worktree.
Browser, computer use and phone surfaces belong to other lanes and are out of scope.

## Baseline & Audit Evidence
Baseline `d4036f5e68` (goat2, 2026-12-08). All `path:line` below are at that commit. Source: inferred from reading
code unless marked observed.

The relay layer is wide. `packages/contracts-rs/src/remoteThreadOps.ts:46-130` (REMOTE_THREAD_OPS) marks every
thread-scoped frame `owner` (forwarded to the thread's machine, often behind a host status flag) except four:
`create_attachment_upload_url` (by design: `send_input` carries the bytes, :97), `mcp_app_request` (:112),
`work_stall_stop` (:55) and `list_desktop_apps` (computer use lane). The web client attaches the thread's machine to
every owner frame (`apps/web/src/host/client/commands.ts:262-283`, `packages/v1/client-runtime/src/goat2/wire.ts:488-525`),
and goat2-host-peer forwards panel frames (`crates/goat2-host-peer/src/remote_panel.rs:7-74`) and thread commands
(`crates/goat2-host-peer/src/thread_commands.rs:55-130`, per-frame field allowlists in `rpc.rs:719-913`). Most gaps are
therefore stale UI gates written before the relay existed.

Desktop renders the web app; its only extra remote gates are Electron conveniences (open in editor, reveal, file drag)
that act on this machine's filesystem and stay local by design.

| # | Surface | Desktop / Web | Mobile | Broken layer | Priority |
|---|---|---|---|---|---|
| 1 | Terminal | PTY, resize, input, list, TUI forwarded (`remote_panel.rs:15-22`). Project scripts hidden on remote threads: `apps/web/src/v1/seam/goat2/terminal/projectScripts.tsx:34`, `:53`, `:78`, `:137` | Terminal panels gated on `remotePanels` (`apps/mobile/src/features/threads/ThreadRouteScreen.tsx:416`): wired | Contract: `subscribe_projects` has no `machine`, so no remote project script list; running one is a forwarded `terminal_open` | P1 (multi-layer) |
| 2 | Files & preview | Tree, read, write, search, asset URLs forwarded (`remoteAssets`). Local only by design: editors and drag `files/V1FilesSurface.tsx:178-179`, reveal `apps/web/src/v1/seam/fileContextMenu.ts:104`, Open in `apps/web/src/v1/seam/remoteOpen.ts:46` | File metadata (size, date) skipped for remote: `apps/mobile/src/features/files/ThreadFilesRouteScreen.tsx:540`, `:544`; media metadata `threads/thread-feed/useThreadFeedMarkdown.tsx:205` | Mobile UI (no remote metadata read) | P2 |
| 3 | Diff / Git | Diff, commits, branches, git actions forwarded. **Checkpoint Restore/Undo hidden** `timeline/V1ThreadTimeline.tsx:490`, `changes/V1ChangesSurface.tsx:432`; **Turn Fork into worktree hidden** `V1ThreadTimeline.tsx:584`. Backend forwards `vcs_diff` turn list (remotePanels), `revert_checkpoint` (`thread_commands.rs:90`, `rpc.rs:859`), `fork_thread` with `worktree` (`rpc.rs:904-912`, remoteSideChatFork) | Git sheets pass `threadId` for remote (`state/use-selected-thread-git-actions.ts:107-111`): wired. No checkpoint UI on mobile at all (parity gap, not remote) | Web UI gate | **P1, fixed in Cycle 1** |
| 4 | Artifacts & visuals | Artifact list/get/read/create/promote/restore/render carry `machine` (`apps/web/src/artifacts/api.ts:38-117`, `thread_commands.rs:63-68`). **MCP App views refused on remote threads**: `remoteThreadOps.ts:112`, `packages/v1/client-runtime/src/goat2/mcpAppMethods.ts:46-60` | Same client runtime refusal | Contract (`McpAppRequest` has no `machine`) + peer relay + client | P1 (multi-layer) |
| 5 | Pull requests | Every PR, issue and check frame forwarded (`remote_panel.rs:34-73`) | Derived refreshes skipped for remote threads (viewed files after a new head, list stats): `apps/mobile/src/state/pull-requests.ts:89`, `:96` | Mobile UI | P2 |
| 6 | Decisions / approvals / secrets | `resolve_request` owner; `answer_secret_request` (remoteSecretAnswers). Host inbox lists local threads only (`crates/goat2-host-core/src/core/inbox_feed.rs:278`), the web watches waiting remote threads instead (`apps/web/src/inbox/InboxBridge.tsx:84-112`): wired. Bot work stall Stop refused on remote (`remoteThreadOps.ts:55`) | Remote inbox rows (`features/decisions/RemoteInboxThreadRow.tsx`): wired | Relay missing for `work_stall_stop` | P2 |
| 7 | Voice / media | Attachments travel with `send_input` (`crates/goat2-host-peer/src/peer.rs:223-226`); images and files via `create_asset_url` (remoteAssets); voice is local speech to text | As web; media metadata gap listed in row 2 | none | none |
| 8 | Memory receipts | `memory_turn_receipt` scoped to the thread's machine (`commands.ts:312-319`, remoteMergeAndReceipts); `memory_search` (remoteMemory). Pending L1 approve/reject frames carry no `machine` (Settings scope, not a thread) | No receipt UI on mobile (parity, not remote) | Contract for L1 approvals | P2 |
| 9 | Side chat / subagents | Side chat start and send on the thread's machine (`apps/web/src/v1/seam/goat2/sideChat/sideChatPort.ts:189`, `:455`): wired | **/side refused on remote** `features/threads/useSideChatCommand.ts:148`, menu hidden `ThreadComposer.tsx:316`; archive side chat hidden `useSideChatHeader.ts:81`; mode change `ThreadComposer.tsx:297`, retry wait `:709`, wake/unsettle/dismiss `ThreadDetailScreen.tsx:617`, `:738`, queued count `:747`, reset schedule `UsageLimitRecoveryCard.tsx:39` all disabled though forwarded (remoteThreadCommands / remoteSideChatFork / delete-archive) | Mobile UI gates | P1 (/side), P2 (rest) |

No P0 was found: every surface either works remotely or says why.

## Decisions
- Cycle 1 takes row 3 only: one web-only change, no Rust, no contract, no files of other lanes, provable on Linux.
- A remote thread gets Restore/Undo when the host has `remotePanels` and `remoteThreadCommands` (the turn list is a
  panel read, the revert a thread command), and the worktree fork choice when it has `remoteSideChatFork`. An older host
  keeps them hidden, as before. One hook (`apps/web/src/v1/seam/goat2/timeline/remoteCheckpointControls.ts`) serves the
  timeline and the Changes panel.
- Next cycles, in order: mobile side chat and stale thread command gates (row 9, needs the mobile simulator screenshot
  rule), MCP App views relay (row 4, contract + peer + client), remote project scripts (row 1, contract + feed).

## Branches & Commits
Branch `goat2_remote_other_surfaces_cycle1` from `d4036f5e68`. PR and head SHA: see the PR.

## Verification
Observed on the Linux lane machine:
- Red first: with the three gates restored, `remoteCheckpointControls.test.tsx` (2 of 4) and
  `V1ChangesSurface.live.test.tsx` (1 of 4) fail; with the change all 8 pass.
- `vitest --project unit` on `apps/web/src/v1/seam/goat2/timeline` and `changes`: 60 files, 401 tests passed.
- `pnpm typecheck` in apps/web passed; `pnpm check:ratchets` passed (file-lines-over-1000 14/14, non-null 320/320).

NOT RUN: browser tests (`test:browser`), Electron dev build, a live two-machine Pen 2 restore against a real peer,
macOS/Windows runs, Rust checks (no Rust changed).

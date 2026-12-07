# Agent attachments and artifacts over Pen 2 (lane AT)

## Goal
Agents attach local files and images to `thread.launch`, `thread.send`, `task.create` and
`origin.report`, on this machine and on linked machines, and pull or push artifacts between linked
hosts, without SSH or scp. Design: [agent-attachments.md](../agent-attachments.md).

## Baseline & Audit Evidence
Baseline `origin/goat2` 356f01d5f9 (2026-12-07). Inferred from reading code at that SHA:
- Every agent input builder passes `attachments: Vec::new()`: `crates/goat2-host-core/src/core/mcp_ops.rs`
  `thread_send` and `thread_start`; `crates/goat2-host-core/src/mcp/remote_dispatch.rs` `thread_launch`,
  `origin_report` (local branch), `execute_remote_launch`, `handle_remote_send`,
  `handle_deliver_origin_report`.
- `crates/goat2-host-peer/src/rpc.rs` `LaunchThread`, `SendThread` and `DeliverOriginReport` carry no
  files and are `deny_unknown_fields` (a new field needs a capability flag).
- The person's composer path already moves bytes between machines:
  `crates/goat2-host-core/src/mcp/remote_attachments.rs` (offer, 1 MiB chunks, SHA-256, `Receiver`), gated
  by `ui_thread_control.attachments/1` and `PeerCapability::ControlThreads` (full peers only).
- GOAT 1 (`origin/dev` 98ff572b9c): `thread.launch` took pending upload ids only
  (`apps/server/src/mcp/ThreadLaunchMcpService.ts:309-320`); no path attachments, no artifact transfer.

## Decisions
- Paths, not upload ids: the calling host admits each path against the calling thread's boundary
  (workspace or worktree, its `blobs/` and `artifacts/`, its `GOAT_SCRATCH`), refuses secret-like files and
  over-cap sizes, and reads every byte from one no-follow handle.
- Local targets bind through `AttachmentUploads` exactly as the person's `send_input` does.
- Remote targets use new agent ops (`AgentAttachmentOffer`/`Chunk`, `RemoteDispatch` capability) over the
  existing `Receiver`; remote launch stages drafts. Flags: `remote_dispatch.attachments/1`,
  `remote_dispatch.report_attachments/1`, `remote_dispatch.artifacts/1`.
- Four PRs: local + contract; remote launch/send/task; origin.report; artifact pull/push.
- Lane OW (`goat2_origin_wake_noise`) also edits `remote_dispatch.rs`; hunks agreed 2026-12-07, the second
  lander rebases.

## Branches & Commits
- `goat2_agent_attachments` from 356f01d5f9.

## Verification
NOT RUN: everything (design phase).

## Audit
- Terra plan review r1 FAIL (5 P1, 3 P2) and r2 FAIL (1 P1, 2 P2), all folded into the design: held-root validation and component-wise no-follow open, owner grants bound to peer/caller/op/key with a file manifest, pinned read sessions for pull, bounded put sessions for push, guard-then-dedupe retry order. The PR 1 code review re-checks the r2 P1 in code.

## Open
- wp1 (PR 1): admission + local attachments.

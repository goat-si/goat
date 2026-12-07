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
- `goat2_agent_attachments` from 356f01d5f9, rebased on 68f5a78de6 before code.
- PR 1 (wp1): admission module `crates/goat2-host-assets/src/assets/agent_files.rs`; host side
  `crates/goat2-host-core/src/mcp/agent_attachments.rs`; `commands.rs` `send_with_agent_attachments`;
  wiring in `mcp_ops.rs` (`thread_send`, `thread_start`) and `remote_dispatch.rs` (`thread_launch`,
  `task_create`); `ThreadStartMcpInput.attachments` (contracts + regenerated TS/schema); args and catalog.

## Verification (PR 1, observed 2026-12-07 on the branch)
- `cargo test -p goat2-host-assets --lib agent_files`: 9 passed (boundary, link at/below the root,
  root swapped for a link before it is held, secrets, empty, cap, image sniffing, verbatim prefixes).
- `cargo test -p goat2-host --test core_behaviour agent_attachments`: 3 passed (A1 image sha256 match and
  keyed retry, thread.start and attachment-only launch, A5 refusals). Failing first: with the uploads
  withheld from the send, A1 failed (`left: 0, right: 1`).
- `cargo test -p goat2-contracts -p goat2-host-api -p goat2-host-mcp-catalog -p goat2-host-mcp
  -p goat2-host-assets`: green after adding `attachments` to the registry/struct parity test.

## Audit
- Terra plan review r1 FAIL (5 P1, 3 P2) and r2 FAIL (1 P1, 2 P2), all folded into the design: held-root validation and component-wise no-follow open, owner grants bound to peer/caller/op/key with a file manifest, pinned read sessions for pull, bounded put sessions for push, guard-then-dedupe retry order. The PR 1 code review re-checks the r2 P1 in code.

## Open
- wp1 (PR 1): admission + local attachments.

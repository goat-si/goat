# Symmetric remote host MCP parity (owner directive 2026-12-09)

Owner directive (2026-12-09): GOAT 2 MCP and control tools should be open between trusted Pen 2 peers by
default; closing them is the opt-out, and "this machine only" is not the default. Work class C4 (Pen 2 peer RPC,
MCP authorization, multi-host symmetry). Base: `goat2` @ `c05ee1f4a0`.

Live friction that started this:

1. `queue.*` and `queued_run.start` take no `host`: held queued input on another machine cannot be read or cancelled.
2. `project.list` with `host` answers `host is not supported: projects are read on this machine`, so dispatchers
   hardcode remote paths.
3. `thread.stop` with `host` answers `Peer caller is not authorized to access this thread` for any thread the caller
   did not launch there, and `thread.interrupt` with `host` requires `runId` and refuses `stopCascade`.

## Status

- P: this file. A: Terra xhigh plan audit r1 CHANGES (3 P1), folded. B: done. C: gates green, C-Gate r1 CHANGES (2 P1) folded, r2 APPROVE.

## Plan audit r1 (Terra xhigh, CHANGES) and what changed

Three P1s, all folded before code:

1. Mode checks were not atomic for stop and queue writes (a mode change between `remote_write_target` and the
   actor command could admit a write above the ceiling). Fix: a new actor wrapper `Msg::Ceiling(mode, msg)`. The
   owning machine runs a full peer's write inside `with_call_ceiling` (a task-local in
   `crates/goat2-host-ports/src/remote_symmetry.rs`); `commands::with_call_deadline` wraps every actor message
   the write sends, and the actor loop refuses it (`runtime_mode_escalation_denied`, nothing done) when the
   thread's live mode is above the ceiling. Runtime mode changes go through the same actor (`Msg::ChangeThread`),
   so check and effect are one step. Under a ceiling `Host::stop_thread` skips its start-in-flight fast path
   (which acts outside the actor); the launcher's stop keeps it. Interrupts keep `InterruptWithCeiling`.
2. Project details carry script commands, which can hold credentials no secret store knows. Fix: another machine
   gets only `remote_project_summary` (id, title, folder, default model, dates, script count), for list and
   read, plus redaction on both machines.
3. `queued_run.start` was refused before routing by `authorize_queued_run_start`, and remote queue writes had no
   proven replay. Fix: the pre-dispatch checks (`authorize_queued_run_start`, `authorize_extra_write`, part5
   `authorize_host`) skip the local ownership check when `host` names a peer (the peer checks it), and every
   remote queue write that fails after sending answers `unknown_outcome` (read `queue.list` with `host` first),
   keyed or not.

P2s folded: a `runId`-less remote interrupt is treated as unfenced like a stop; tests cover worker, older
sender and older owner, host inside args, read-vs-write op mismatch.

## C-Gate (xai/grok-4.7 xhigh, owner directive 2026-12-09 to use Grok for new subagents)

- r1 on `07fd68e7ac`: CHANGES. P1: `stop_remote` sent a caller mode read before the handshake with no recheck; a
  launcher's remote stop/interrupt skipped the actor ceiling. P2: Plan not rechecked after the handshake for queue
  writes; project summaries sent the raw `defaultModelSelection` (free-text options). P3: host-aware pre-auth
  swallowed resolve errors and a missing `threadId`; pre-send queue write failures reported `unknown_outcome`.
- Fixed in `734ca81220`: `recheck_caller` (live run, same mode, not Plan) right before a mode-bearing stop or queue
  write leaves; the launcher's stop/interrupt with a mode runs under the stricter of binding and caller ceiling in
  the actor (an older sender without a mode keeps the unchanged fast path); projects send a clamped
  `instance/model` label; pre-auth propagates errors and requires `threadId`; only retryable (possibly sent)
  failures become `unknown_outcome`.
- r2 on `734ca81220`: APPROVE. Fix-forward noted: a stop to a peer without `stop_any/1` (old launcher-only frame)
  still does not recheck liveness/Plan after the handshake, as before this change.

## Verification (merged tip with `origin/goat2` @ `3676f7f336`)

- Red: with the `Msg::Ceiling` wrap and the full-peer path removed, `symmetry_tests` failed 3 of 5
  (`a_full_peer_stops_and_interrupts…`, `the_actor_refuses_a_write_above_the_call_ceiling`,
  `queue_and_stop_with_host_reach…`); restored, all pass.
- `cargo clippy -p goat2-host-{peer,ports,core,mcp,ws,api,mcp-catalog} --all-targets -- -D warnings`: exit 0.
- `cargo fmt --check` on the touched crates: exit 0.
- `RUST_TEST_THREADS=4 cargo test --no-fail-fast` on the same seven crates: 2162 passed, 1 failed:
  goat2-host-core runtime_locations::tests::the_record_holds_each_runtimes_default_instance_binary, which arrived
  with origin/goat2 (#4789 adds a grok runtime target the test's expected list lacks); this branch does not touch
  runtime_locations.rs or the provider crates. NOT RUN: that test on the bare goat2 tip (separate build).
- `pnpm check:ratchets`: pass, `host-core-src-lines` 170285 / 170313 (offset by moving
  `core/command_lock.rs` and `core/pressure_schedule.rs` to goat2-host-ports).
- `node scripts/check-discipline.ts <merge-base> HEAD`: 0 findings.
- NOT RUN: live two-machine Pen 2 run (no second linked machine from this lane); covered by the in-process
  two-host `/mesh/rpc` test. NOT RUN: Windows/macOS hosts (host change, post-merge run on the other OS per review
  rules). NOT RUN: full workspace `cargo test` (touched crates and their reverse deps in the PR's fast CI).

## How remote calls are authorized today

- Transport: `/mesh/rpc` streams between Pen-proved bound members. `PeerAccess::peer_may`
  (`crates/goat2-host-peer/src/access.rs`) maps each member's `PeerRole` to capabilities: `Peer` (the default role
  of a member) has everything including `RemoteThreads`; `Worker` has `RemoteDispatch` but not `RemoteThreads`;
  `Voter` and `Phone` get no agent operations; a revoked member gets nothing.
- Each `PeerRpcBody` variant names its stream capability (`required_capability` in `access.rs`).
- Thread writes from another machine (`thread.send`, `thread.organize`, `thread.resend`) use `remote_write_target`
  (`crates/goat2-host-core/src/mcp/remote_dispatch/peer_auth.rs`): the launcher (launch binding and its ceiling) or,
  for a full peer (`RemoteThreads`), any thread whose runtime mode is not above the caller's mode. Reads
  (`thread.read/status/wait`) use `peer_readable_card`: the launcher, or any thread for a full peer.
- The exceptions today are `handle_remote_stop` and `handle_remote_interrupt` (`peer_thread_ops.rs`): they call
  `authorize_peer_thread` (launcher only), and their wire ops carry no caller runtime mode. That is friction 3.
- Caller-side protections that stay: `verify_caller_active` (live run, fence), `remote_send_ceiling` (an outside
  client's read-only token may not write; otherwise the calling thread's mode), Plan-mode callers may not write,
  `caller_brain_stamp` for the Pool main bot's writes, and `remote_outdated` with nothing sent to a peer that does
  not advertise the operation's capability.

## Trust rules (default open, opt-out closes)

- Default open: a bound member in the default `Peer` role (a full peer, `RemoteThreads`) may read any thread-scoped
  state on the machine and change any thread whose runtime mode is not above the calling thread's (or the outside
  client token's) mode. `thread.send` already follows this rule; every Slice 1 path adopts it.
- Opt-out: the owner closes a machine to another by giving that member a narrower role (`Worker`: only the threads it
  launched there; `Voter`/`Phone`: no agent operations) or by revoking it. Slice 1 adds no new switch: the role is
  the existing per-member policy, and every Slice 1 handler reads it through `peer_may(.., RemoteThreads)`.
- Never opened by this work: secrets and secret cards (`handoff.create`; values never cross Pen 2), bot identity
  (`bot.create/update`), mesh trust (`machine.connect/trust/forget`), screen and computer-use consent (`screen.run`,
  `computer_use.*`, `device.*`), and caller-bound state (the caller's own artifacts, attachments, inbox, waits,
  notes). Settings writes keep `ManageSettings` (full peers only).
- Unchanged ceilings: runtime mode ceiling, Plan mode, read-only outside tokens, brain fence; an approval-required
  caller still needs its own person's approval on its own machine before a write leaves it.

## Audit matrix

Every catalog path (`crates/goat2-host-mcp-catalog/src/registry.json` and `src/catalog/*.json`). Status: `remote` is
`hostRoutable` with `host`; `remote (own route)` takes `host` and its handler routes it; `Slice 1` is this change;
`gap` is local only today and should open in a later slice; `local by design` stays on the caller's machine for the
stated reason. 177 paths: 26 remote, 15 remote (own route), 12 Slice 1, 61 gaps, 63 local by design.

| path | catalog file | effect | status | note |
|---|---|---|---|---|
| `appearance.theme_read` | appearance | read | gap: Slice 2+ | local only today |
| `appearance.theme_set` | appearance | write | gap: Slice 2+ | local only today |
| `artifact.create` | artifact | write | local by design | caller-owned; artifact.pull/push move them |
| `artifact.delete` | artifact | destructive | local by design | caller-owned |
| `artifact.list` | artifact | read | local by design | caller-owned |
| `artifact.promote` | artifact | write | local by design | caller-owned |
| `artifact.pull` | artifact_transfer | write | remote (own route) | takes host, routed by its own handler |
| `artifact.push` | artifact_transfer | write | remote (own route) | takes host, routed by its own handler |
| `artifact.read` | artifact | read | local by design | caller-owned |
| `artifact.update` | artifact | write | local by design | caller-owned |
| `attachment.discard` | attachment | destructive | local by design | caller-bound |
| `attachment.pending_list` | attachment | read | local by design | caller-bound |
| `attachment.prepare_upload` | attachment | destructive | local by design | caller-bound uploads; agent files cross via agent attachments |
| `bot.cancel_wait` | registry | write | local by design | caller-bound |
| `bot.create` | control_extended | destructive | local by design | person-only boundary (bot identity and tools) |
| `bot.list` | control_extended | read | gap: Slice 2+ | local only today |
| `bot.list_waits` | registry | read | local by design | caller-bound |
| `bot.notes_change` | registry | write | local by design | caller-bound |
| `bot.notes_read` | registry | read | local by design | caller-bound |
| `bot.proposals` | registry | read | local by design | caller-bound |
| `bot.propose` | registry | write | local by design | caller-bound |
| `bot.read` | control_extended | read | gap: Slice 2+ | local only today |
| `bot.update` | control_extended | destructive | local by design | person-only boundary |
| `bot.wait_until` | registry | write | local by design | caller-bound |
| `channel.list` | control_extended | read | gap: Slice 2+ | local only today |
| `channel.status` | control_extended | read | gap: Slice 2+ | local only today |
| `code.run` | registry | write | local by design | local sandbox; inner goat.call routes per path |
| `computer_use.request` | computer_use | write | local by design | person consent on the machine with the screen |
| `computer_use.update` | computer_use | write | local by design | person consent on the machine with the screen |
| `decision.answer` | registry | destructive | remote (own route) | takes host, routed by its own handler |
| `decision.escalate` | registry | write | local by design | routes to the person inbox; parent-local |
| `decision.list` | registry | read | remote (own route) | takes host, routed by its own handler |
| `decision.read` | registry | read | remote (own route) | takes host, routed by its own handler |
| `decision.request` | core_extra | write | local by design | caller-bound |
| `device.close` | device | destructive | local by design | as device.list |
| `device.list` | device | read | local by design | per machine device service; person UI has MESH_CAP_UI_REMOTE_DEVICES |
| `device.open` | device | write | local by design | as device.list |
| `device.screenshot` | device | read | local by design | as device.list |
| `docs.read` | docs | read | local by design | machine-independent |
| `docs.search` | docs | read | local by design | machine-independent |
| `environment.read` | control | read | gap: Slice 2+ | local only today |
| `environment.settings_read` | control | read | remote | routed over Pen 2 |
| `environment.settings_schema` | control_extended | read | gap: Slice 2+ | local only today |
| `environment.settings_update` | control | destructive | remote | routed over Pen 2 |
| `environment.usage` | control | read | remote | routed over Pen 2 |
| `handoff.create` | registry | write | local by design | person-only secret card; secrets never cross Pen 2 |
| `handoff.withdraw` | registry | write | local by design | caller-bound |
| `host.diagnostics` | host | read | remote (own route) | takes host, routed by its own handler |
| `host.status` | host | read | remote | routed over Pen 2 |
| `html.list` | registry | read | gap: Slice 2+ | local only today |
| `html.preview` | html | read | local by design | caller-bound |
| `html.render` | registry | write | local by design | caller-bound render |
| `machine.color_set` | appearance | write | gap: Slice 2+ | local only today |
| `machine.complete_drain` | control | destructive | remote | routed over Pen 2 |
| `machine.connect` | control | destructive | local by design | person-only mesh trust; a peer must never grant itself trust |
| `machine.cordon` | control | destructive | remote | routed over Pen 2 |
| `machine.decommission` | control | destructive | remote (own route) | takes host, routed by its own handler |
| `machine.decommission_status` | control | read | remote (own route) | takes host, routed by its own handler |
| `machine.drain` | control | destructive | remote | routed over Pen 2 |
| `machine.forget` | control | destructive | local by design | person-only (hub uses MachineForget for decommission) |
| `machine.hide` | control | write | gap: Slice 2+ | local only today |
| `machine.placement` | control | read | gap: Slice 2+ | local only today |
| `machine.status` | control | read | gap: Slice 2+ | local only today |
| `machine.trust` | control | destructive | local by design | person-only mesh trust |
| `machine.uncordon` | control | destructive | remote | routed over Pen 2 |
| `machine.unhide` | control | write | gap: Slice 2+ | local only today |
| `mailbox.close` | mailbox | write | gap: Slice 3 | Slice 3 |
| `mailbox.read` | mailbox | read | gap: Slice 3 | Slice 3 |
| `mailbox.register` | mailbox | write | local by design | mailboxes are per host; Slice 3 |
| `mailbox.send` | mailbox | write | gap: Slice 3 | Slice 3 |
| `mailbox.wait` | mailbox | read | gap: Slice 3 | Slice 3 |
| `mcp_server.list` | control_extended | read | gap: Slice 2+ | local only today |
| `mcp_server.status` | control_extended | read | gap: Slice 2+ | local only today |
| `memory.edit` | memory | write | local by design | synced |
| `memory.forget` | memory | destructive | local by design | synced |
| `memory.read` | memory | read | local by design | synced |
| `memory.remember` | memory | write | local by design | synced |
| `memory.search` | memory | read | local by design | memory syncs between peers (memory_sync); no routing needed |
| `memory.source` | memory | read | local by design | synced |
| `memory.status` | memory | read | local by design | per machine sync status; Slice 3 candidate read |
| `operation.cancel` | operation | destructive | local by design | caller-bound |
| `operation.read` | operation | read | local by design | caller-bound operation ids |
| `operation.wait` | operation | read | local by design | caller-bound |
| `origin.report` | remote_dispatch | write | local by design | caller-bound; delivered over Pen 2 already |
| `project.clone` | part5_ops | write | gap: Slice 2+ | local only today |
| `project.create` | project | destructive | gap: Slice 2+ | local only today |
| `project.delete` | part5_ops | destructive | gap: Slice 2+ | local only today |
| `project.list` | project | read | Slice 1 | local only today: add host |
| `project.read` | project | read | Slice 1 | local only today: add host |
| `project.update` | project | destructive | gap: Slice 2+ | local only today |
| `provider.addable_list` | provider | read | remote | routed over Pen 2 |
| `provider.check` | control | destructive | remote | routed over Pen 2 |
| `provider.diagnose` | provider | read | remote | routed over Pen 2 |
| `provider.list` | provider | read | remote | routed over Pen 2 |
| `provider.set_default` | control | destructive | remote | routed over Pen 2 |
| `provider.set_enabled` | control | destructive | remote | routed over Pen 2 |
| `provider.update` | control | destructive | remote | routed over Pen 2 |
| `pull_request.action` | pull_request | write | gap: Slice 2+ | local only today |
| `pull_request.activity` | pull_request | read | gap: Slice 2+ | local only today |
| `pull_request.checks` | pull_request | read | gap: Slice 2+ | local only today |
| `pull_request.link` | pull_request | write | gap: Slice 2+ | local only today |
| `pull_request.list` | pull_request | read | remote (own route) | takes host, routed by its own handler |
| `pull_request.read` | pull_request | read | gap: Slice 2+ | local only today |
| `pull_request.unwatch` | pull_request | write | gap: Slice 2+ | local only today |
| `pull_request.watch` | pull_request | write | gap: Slice 2+ | local only today |
| `queue.cancel` | queue | destructive | Slice 1 | local only today: add host |
| `queue.edit` | queue | write | Slice 1 | local only today: add host |
| `queue.list` | queue | read | Slice 1 | local only today: add host |
| `queue.promote_to_steer` | part5_ops | write | Slice 1 | local only today: add host |
| `queue.read` | queue | read | Slice 1 | local only today: add host |
| `queue.reorder` | queue | write | Slice 1 | local only today: add host |
| `queue.resume` | queue | write | Slice 1 | local only today: add host |
| `queued_run.start` | registry | destructive | Slice 1 | local only today: add host |
| `request.ask` | registry | write | local by design | caller-bound; remote workers reach the parent through decision.* |
| `review_findings.export` | review_findings | read | local by design | caller-bound |
| `review_findings.record` | review_findings | write | local by design | caller-bound review task |
| `schedule.create` | schedule | destructive | gap: Slice 2+ | local only today |
| `schedule.delete` | schedule | destructive | gap: Slice 2+ | local only today |
| `schedule.delivery_list` | schedule | read | gap: Slice 2+ | local only today |
| `schedule.list` | schedule | read | gap: Slice 2+ | local only today |
| `schedule.run` | schedule | destructive | gap: Slice 2+ | local only today |
| `schedule.update` | schedule | destructive | gap: Slice 2+ | local only today |
| `scheduler.status` | schedule | read | gap: Slice 2+ | local only today |
| `screen.run` | registry | write | local by design | admitted screen targets are per machine; cross-machine screen use needs its own consent design |
| `secret.list` | control_extended | read | local by design | secret metadata stays on its machine; values never cross |
| `skill.list` | control_extended | read | gap: Slice 2+ | local only today |
| `skill.set_enabled` | control_extended | destructive | gap: Slice 2+ | local only today |
| `ssh.host_add` | ssh | write | remote (own route) | takes host, routed by its own handler |
| `ssh.host_forget` | ssh | destructive | local by design | person-level SSH trust |
| `ssh.host_list` | ssh | read | local by design | lists this machine's SSH config |
| `ssh.host_prepare` | ssh | write | remote (own route) | takes host, routed by its own handler |
| `ssh.host_status` | ssh | read | remote (own route) | takes host, routed by its own handler |
| `ssh.thread_launch` | ssh | write | remote | routed over Pen 2 |
| `surface.call` | registry | destructive | local by design | dispatcher; each target path routes itself |
| `surface.describe` | registry | read | gap: Slice 2+ | takes host but refuses it until remote describe routing exists |
| `task.cancel` | core_extra | destructive | remote (own route) | takes host, routed by its own handler |
| `task.create` | remote_dispatch | write | remote | routed over Pen 2 |
| `task.read` | core_extra | read | remote | routed over Pen 2 |
| `terminal.clear` | terminal | destructive | gap: Slice 2+ | local only today |
| `terminal.close` | terminal | destructive | gap: Slice 2+ | local only today |
| `terminal.list` | terminal | read | gap: Slice 2+ | local only today |
| `terminal.open` | terminal | destructive | gap: Slice 2+ | local only today |
| `terminal.read` | terminal | read | gap: Slice 2+ | local only today |
| `terminal.restart` | terminal | destructive | gap: Slice 2+ | local only today |
| `terminal.write` | terminal | destructive | gap: Slice 2+ | local only today |
| `thread.diff` | part5_ops | read | gap: Slice 2+ | local only today |
| `thread.fork` | registry | destructive | local by design | fork is created next to its source; remote side chat/fork exists for the person UI |
| `thread.interrupt` | registry | destructive | Slice 1 | remote today, launcher only + runId required: open to full peers, runId optional |
| `thread.launch` | remote_dispatch | write | remote | routed over Pen 2 |
| `thread.list` | registry | read | remote | routed over Pen 2 |
| `thread.merge_back` | registry | destructive | local by design | source and target are one machine by definition |
| `thread.organize` | registry | destructive | remote | routed over Pen 2 |
| `thread.read` | registry | read | remote | routed over Pen 2 |
| `thread.replies_inbox` | registry | read | local by design | caller-bound inbox |
| `thread.report_result` | registry | write | local by design | caller-bound; remote reports travel by origin.report |
| `thread.resend` | registry | destructive | remote | routed over Pen 2 |
| `thread.search` | core_extra | read | remote (own route) | takes host, routed by its own handler |
| `thread.send` | registry | write | remote | routed over Pen 2 |
| `thread.send_attachments` | attachment | destructive | local by design | caller-bound; thread.send with host carries files |
| `thread.start` | registry | write | local by design | local child; remote work uses thread.launch/task.create with host |
| `thread.status` | remote_dispatch | read | remote | routed over Pen 2 |
| `thread.stop` | registry | destructive | Slice 1 | remote today, launcher only: open to full peers under caller mode |
| `thread.turn_diff` | registry | read | gap: Slice 2+ | local only today |
| `thread.unwatch` | core_extra | write | remote | routed over Pen 2 |
| `thread.wait` | registry | read | remote (own route) | takes host, routed by its own handler |
| `user.send` | registry | write | local by design | caller-bound person message |
| `workspace.list` | workspace | read | gap: Slice 2+ | local only today |
| `workspace.read` | workspace | read | gap: Slice 2+ | local only today |
| `workspace.search` | workspace | read | gap: Slice 2+ | local only today |
| `workspace.write` | workspace | destructive | gap: Slice 2+ | local only today |
| `worktree.cleanup` | worktree | destructive | gap: Slice 2+ | local only today |
| `worktree.handoff` | part5_ops | write | gap: Slice 2+ | local only today |
| `worktree.inventory` | worktree | read | gap: Slice 2+ | local only today |
| `worktree.list` | worktree | read | gap: Slice 2+ | local only today |
| `worktree.remove` | worktree | destructive | gap: Slice 2+ | local only today |
| `worktree.restore` | part5_ops | write | gap: Slice 2+ | local only today |
| `worktree.status` | part5_ops | read | gap: Slice 2+ | local only today |

## Slice 1 plan

### Wire (`crates/goat2-host-peer`)

- `peer.rs`: three capabilities, appended to `MESH_CAPABILITIES`:
  - `MESH_CAP_REMOTE_STOP_ANY` = `remote_dispatch.stop_any/1`: the peer reads `callerRuntimeMode` on `StopThread` and
    `InterruptThread` and then authorizes them as a remote send (launcher, or any thread for a full peer, under the
    mode), and takes `InterruptThread` without `runId` (the active run, as the local interrupt does).
  - `MESH_CAP_REMOTE_QUEUE` = `remote_dispatch.queue/1`: `QueueRead` and `QueueWrite`.
  - `MESH_CAP_REMOTE_PROJECTS` = `remote_dispatch.projects/1`: `ProjectRead`.
- `rpc.rs`:
  - `StopThread` gains `caller_runtime_mode: Option<RuntimeMode>` (serde default, not serialized when None).
  - `InterruptThread`: `run_id` becomes `Option<RunId>` (default, not serialized when None) and it gains
    `caller_runtime_mode: Option<RuntimeMode>`. Old senders always send `runId` and no mode, so their frames decode
    unchanged; a new sender sends a mode, or omits `runId`, only to a peer advertising `stop_any/1` (older peers
    decode with `deny_unknown_fields` and would refuse the frame).
  - `QueueRead { caller_thread_id, path, args }` for `queue.list` and `queue.read`;
    `QueueWrite { caller_thread_id, caller_runtime_mode, path, args }` for `queue.edit`, `queue.cancel`,
    `queue.reorder`, `queue.resume`, `queue.promote_to_steer` and `queued_run.start`;
    `ProjectRead { caller_thread_id, path, args }` for `project.list` and `project.read`. `args` is the MCP args
    object with `host` removed; the receiver decodes it with the same `deny_unknown_fields` arg types and refuses a
    `host` inside it or an unknown path.
  - `is_agent_write`: `QueueWrite` true (brain fence), `QueueRead` and `ProjectRead` false.
- `access.rs` `required_capability`: the three new variants need `RemoteDispatch` on the stream; their handlers then
  require `RemoteThreads` for anything beyond the caller's own launches (projects: always `RemoteThreads`).
  `crates/goat2-host-ws/src/ws/peer/rpc.rs` classifies them with the other agent operations.

### Owning machine (peer side, `crates/goat2-host-core/src/mcp/remote_dispatch/`)

- `handle_remote_stop`: with `caller_runtime_mode` it picks the thread with `remote_write_target` (the launcher, or
  for a full peer any thread not above the mode); without it (an older sender) it keeps the launcher-only rule.
- `handle_remote_interrupt`: the same choice; with a mode the interrupt always runs through
  `interrupt_thread_with_ceiling` with the stricter of the target's ceiling and an outside client's ceiling (checked
  in the thread's actor). A missing `runId` is accepted only together with a mode (new senders).
- New `peer_queue.rs`: `QueueRead` uses `peer_readable_card`, `QueueWrite` uses `remote_write_target`; `threadId` is
  required (the caller's own thread is not on this machine). Writes run the same commands as the local handlers
  (`EditQueued`, `CancelQueued`, `ReorderQueued`, `ResumeQueue`, `PromoteToSteer`, `start_queued_input`) through
  helpers shared with them, keyed `remote:<peer>:<callerThread>:<path>:<clientRequestId>`.
  `queue.promote_to_steer` refuses an approval-required caller mode, as locally.
- New `ProjectRead` handler: full peers only; runs the local `project.list`/`project.read` with `host` cleared and
  redacts the answer with this machine's secrets (`crate::control::redact_host_value`) before it leaves.

### Calling machine

- `thread.stop`/`thread.interrupt` with `host` (`remote_control.rs`): send `remote_send_ceiling` as
  `callerRuntimeMode` to a `stop_any/1` peer; an interrupt without `runId` to an older peer answers `remote_outdated`
  with nothing sent. An interrupt without `runId` is unfenced like a stop: a failure after sending is
  `unknown_outcome`, never a plain retry. `stopCascade` stays refused on both machines (the local `thread.interrupt`
  refuses it too; parity first, cascade is Slice 2).
- `queue.*` and `queued_run.start`: the arg types gain `host` (`goat2-host-ports` `QueueListArgs` to
  `QueueResumeArgs` and `QueuePromoteToSteerArgs`, `goat2-host-api` `QueuedRunStartArgs`). The local handlers route a
  `host` naming a peer after the caller-side checks they already make (approval for writes,
  `require_not_approval_required` for promote) through a new `queue_remote`: live caller, mode ceiling, Plan refusal
  for writes, handshake, `remote_outdated` without the capability, brain stamp for writes, `host` added to the
  answer. An unkeyed write that fails after sending is `unknown_outcome`.
- `project.list`/`project.read`: drop the refusal in `crates/goat2-host-mcp/src/mcp/call_pipeline.rs` and `mcp_ops`
  for these two (create and update keep it) and route a peer `host` through a new `project_remote`.
- Catalog: `host` in the input schema and `hostRoutable: true` for the 10 queue and project paths (their reconcile
  reads are routable too); the guides say what a peer may do and that an older GOAT 2 answers `remote_outdated`.

### Ratchet

`host-core-src-lines` is at its cap (170313/170313). New host-core production lines are offset in the same change by
moving pure, host-free code out of host-core (arg validation and wire helpers into `goat2-host-ports` or
`goat2-host-peer`). No ratchet is raised.

### Tests (red first)

- `goat2-host-peer`: an old-shape `StopThread`/`InterruptThread` frame still decodes; the new fields are not
  serialized when None; the new variants need `RemoteDispatch` and are refused for Voter and Phone; `is_agent_write`
  classes.
- `goat2-host-core` peer side: a full peer stops and interrupts (without `runId`) a thread it did not launch; a
  `Worker` member is refused (`not_authorized`); a thread above the caller mode is refused
  (`runtime_mode_escalation_denied`); a frame without a mode keeps launcher only; queue reads and writes for a full
  peer, refused for a worker and above the ceiling, `host` inside args refused; projects for a full peer, refused for
  a worker.
- `goat2-host-core` two hosts (fake dialer, as `remote_dispatch_brain_tests.rs`): `queue.list` and `thread.stop` with
  `host` end to end; a peer without the capability answers `remote_outdated` and receives nothing.
- `goat2-host-mcp`: `project.list` with `host` is no longer refused at decode (create and update still are); the
  registry contract tests pass with the new `hostRoutable` entries.

### Gates (C)

`cargo test` for goat2-host-peer, goat2-host-core (touched modules plus remote_dispatch), goat2-host-mcp,
goat2-host-mcp-catalog and goat2-host-ws; `cargo clippy -D warnings` and `cargo fmt --check` on them;
`pnpm check:ratchets`; `scripts/check-discipline.ts` with 0 findings; Terra xhigh diff review (at most 2 rounds).

## Follow-up slices

- Slice 2: `schedule.*` and `scheduler.status`, `worktree.*`, `workspace.*`, `thread.diff` and `thread.turn_diff`,
  `terminal.*` (thread-scoped remote Files and terminal exist for the person UI; agents get the same),
  `project.create/update/clone/delete`, `pull_request.read/checks/activity`, `stopCascade` on both machines, and
  `surface.describe` with `host`.
- Slice 3: machine-scoped reads (`machine.status/placement`, `environment.read/settings_schema`, `skill.list`,
  `mcp_server.*`, `bot.list/read`, `channel.*`, `memory.status`, `html.list`), `mailbox.*`,
  `pull_request.action/link/watch`, appearance.
- Local `thread.stop` and queue writes still need the caller's own child or launch on the same machine, while a remote
  full peer reaches any thread under the mode ceiling (as local `thread.send` already does). Aligning local stop and
  queue writes with send is an owner decision recorded here and left unchanged in Slice 1.

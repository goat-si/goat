# Symmetric remote host MCP parity, Slice 2 (owner directive 2026-12-09)

Follows [Slice 1](./2026-12-09-symmetric-remote-host-mcp-parity.md) (#4797, merged as `4e1fe424ac`): MCP is open
between trusted Pen 2 peers by default and a narrower peer role closes it. Slice 2 opens the next families so an
agent inspects and manages another machine without SSH. Work class C4 (Pen 2 peer RPC, MCP authorization, a new
wire capability). Base: `goat2` @ `4e1fe424ac`.

## Status

- P: this file. A: A-Gate (xai/grok-4.7 xhigh) r1 CHANGES (2 P1), folded below. B: done. C: gates green, C-Gate r1 CHANGES (1 P1) folded, r2 APPROVE.

## Plan audit r1 (A-Gate, xai/grok-4.7 xhigh, CHANGES) and what changed

1. P1 `pull_request.list` with `scope: "search"` is not a thread read: it takes no `threadId`
   (`extra_dispatch_pr_search.rs`) and lists everything the machine's forge account sees. Fix: with `machine` the
   linked scope only (`threadId` required); a search is refused (`invalid_params`) on both machines and stays a
   follow-up (full peers only, forge `host` kept, no thread impersonated).
2. P1 owning-side schedule writes must store the caller's mode and never run the local handlers (they take the
   caller's run fence and project). As built: `peer_schedule_write` builds the request through the shared
   `schedule_create_as`/`schedule_update_as` with an explicit creator (`creatorRuntimeMode` = the caller's mode,
   the project's model and folder), never `mcp_schedule_*`; an unset mode would run full-access
   (`runner.rs` default), so it is always set.
3. P2 synthetic caller: the owning machine's caller is the card it just authorized (its id, its kind, a
   `peer:<node>` run id) and `threadId` is required and equal to it, so `thread.turn_diff`'s
   `readable_local_thread` and `resolve_thread_target` never reach another thread.
4. P2 a bot run that creates a schedule on another machine calls `bot::guards::schedule_created` on its own run.
   Fix-forward: the caller-side approval card does not name the target machine yet (the grant stays
   `schedule.write`).
5. Added from the audit: the calling machine runs the same `decode_surface_call` before anything is sent, so a
   missing `threadId`, a search, `projectId` on a workspace path or `bindToCurrentThread: true` never leave it.

## Audit (what each family does locally, and what a peer needs)

| family | local handler | how it finds its target | remote rule |
|---|---|---|---|
| `thread.diff`, `thread.turn_diff` | part5 `handle_thread_diff`, `Host::mcp_thread_turn_diff` | `resolve_thread_target(caller, threadId)`: self, child or local launch | `threadId` required; launcher, or any thread for a full peer (`peer_readable_card`) |
| `worktree.status` | part5 `handle_worktree_status` | same | same |
| `workspace.list/read/search` | `Host::mcp_workspace_*` | `workspace_root(caller, threadId, projectId)`: caller card or `own_child` | `threadId` required, `projectId` refused on another machine |
| `pull_request.read/checks/activity` | extra_dispatch `handle_pr_detail` | `resolve_thread_target` | `threadId` required, as above |
| `pull_request.list` | extra_dispatch `handle_pr_list` | `resolve_thread_target` or the caller's own threads | `threadId` required; the machine is named by `machine`, because `host` on this path already means the forge host of `scope: "search"` (the Slice 1 matrix called it "remote (own route)"; that was the forge host) |
| `schedule.list`, `schedule.delivery_list`, `scheduler.status` | `Host::schedule_*` | the calling thread's project | full peers only; `projectId` optional on another machine (absent: every project) |
| `schedule.create/update/delete` | `Host::mcp_schedule_*` behind `fence_and_authorize_schedule_write` | the calling thread's card (project, mode, model, folder, binding) and its run fence | full peers only, writes under the caller's runtime mode (below) |
| `terminal.*` | `Host::terminal_*` | handles of the calling thread's own terminals; no `threadId` | deferred (below) |

Every read handler above uses the caller only to find its one target thread (self, child or launch) and reads
nothing else from it: no run fence, no live-run check, no write. That lets the owning machine authorize the thread
itself and then run the unchanged local read with that thread as the caller, so a peer's read and a local read
answer the same shape from the same code.

## Trust rules (unchanged from Slice 1)

- Thread-scoped reads: the thread's launcher, or any thread for a full peer (`PeerRole::Peer`, `RemoteThreads`).
  A `Worker` member reads only threads it launched; `Voter`/`Phone` get no agent operations; revoked gets nothing.
- Machine-scoped schedules: full peers only (`RemoteThreads`); schedules are machine state, never a worker's launch.
- Writes never above the caller's runtime mode; Plan-mode callers never write; an approval-required caller needs
  its own person's approval on its own machine before the write leaves (the existing schedule gate asks it).
- Answers are redacted on the owning machine (`redact_host_value`) and again on the calling machine.

## C-Gate (xai/grok-4.7 xhigh)

- r1 on `b17d57e302`: CHANGES. P1: a webhook schedule (or a `signature` on any trigger) was sent to the
  owner before the owner refused it, so the plaintext HMAC secret crossed Pen 2. P2: the caller's approval card did
  not name the machine; `scheduler.status` with `host` fanned out to the owner's own peers. P3: the
  `project.list` `remote_outdated` text changed (now the shared "to reach its projects ... nothing was sent there").
- Fixed: `decode_surface_call` runs `validate_create`/`validate_update` and refuses a webhook trigger, any
  `signature` and `freshSession: true` on both machines (the two-host test asserts nothing is sent and no frame
  carries the secret); the pipeline runs the schedule gate inside `with_schedule_machine` and the card reads
  "Allow this agent to manage scheduled tasks on <machine>?" (test); the owner answers `scheduler.status` with
  `local: true` forced.
- r2 on `76a8e38318`: APPROVE, no new P0/P1. Fix-forward (P2): the card names the raw `host` before it is
  resolved and Always allow stays thread-wide `schedule.write`; the owner's own refusal checks a webhook kind but
  not a signature on another trigger (unreachable while `decode_surface_call` runs first on both machines);
  `resolve_target_host` treats a peer whose display name equals this machine's as local (Slice 1 behavior).
  P3: the shared `remote_outdated` text for `project.list`; one wire assertion covers one create shape.

## Plan

### Wire (`crates/goat2-host-peer`)

- `remote_surface.rs` (new, pure): the path table. Each path names its capability, whether it is a write, and
  whether it is thread- or machine-scoped:
  - `MESH_CAP_REMOTE_DIFF` = `remote_dispatch.diff/1`: `thread.diff`, `thread.turn_diff`.
  - `MESH_CAP_REMOTE_WORKSPACES` = `remote_dispatch.workspaces/1`: `workspace.list`, `workspace.read`,
    `workspace.search`, `worktree.status`.
  - `MESH_CAP_REMOTE_PULL_REQUESTS` = `remote_dispatch.pull_requests/1`: `pull_request.read`, `.checks`,
    `.activity`, `.list`.
  - `MESH_CAP_REMOTE_SCHEDULES` = `remote_dispatch.schedules/1`: `schedule.list`, `schedule.delivery_list`,
    `scheduler.status` (reads), `schedule.create`, `schedule.update`, `schedule.delete` (writes).
  All four join `MESH_CAPABILITIES`. A later slice adds a path by adding a capability, so an older peer is told
  apart (`remote_outdated`, nothing sent).
- `rpc.rs`: `SurfaceRead { callerThreadId, path, args }` and `SurfaceWrite { callerThreadId, callerRuntimeMode,
  path, args }`; `args` are the MCP arguments without `host`/`machine`. `is_agent_write`: write true (brain fence).
- `access.rs`: both need `RemoteDispatch` on the stream; the handler narrows (thread reads: launcher or
  `RemoteThreads`; schedules: `RemoteThreads`). `goat2-host-ws` classifies them with the agent operations.

### Shared decode (`crates/goat2-host-ports/src/remote_symmetry.rs`)

`RemoteSurfaceCall::decode(path, args)`: decodes with the path's own `deny_unknown_fields` type; refuses an unknown
path, a `host` or `machine` inside (a peer never forwards to a third machine), a missing `threadId` on a
thread-scoped path, `projectId` on workspace paths, and `bindToCurrentThread: true` on schedule writes. The owning
machine also refuses a read that arrives as a write or the reverse.

### Arguments

`host: Option<String>` (not serialized when absent) on `ThreadDiffArgs`, `WorktreeStatusArgs`, `ThreadTurnDiffArgs`,
`WorkspaceListArgs`, `WorkspaceReadArgs`, `WorkspaceSearchArgs`, `PullRequestReadArgs`, `PullRequestChecksArgs`,
`PullRequestActivityArgs`, `ScheduleCreateArgs`, `ScheduleListArgs`, `ScheduleUpdateArgs`, `ScheduleDeleteArgs`,
`ScheduleDeliveryListArgs`, `SchedulerStatusArgs`; `machine: Option<String>` on `PullRequestListArgs`. A `host`
naming this machine runs locally as before.

### Calling machine

- One hook at the top of `run_handler` (`crates/goat2-host-mcp/src/mcp/handlers.rs`), after decoding, the
  caller-side gates, key reservation and the brain fence: `McpHost::surface_remote(caller, path, args)` (default
  `None`). The host answers `None` unless the path is in the table and its `host` (`machine`) names a peer.
- `surface_remote` (host-core, generic over the table; the Slice 1 `queue_remote` shape): live caller; a write
  takes `remote_send_ceiling` and refuses Plan mode; handshake; a peer without the path's capability answers
  `remote_outdated` with nothing sent; a write rechecks the caller (`recheck_caller`) and stamps its brain permit;
  `host` is added to the answer, which is redacted here too. A write whose failure may have followed the send is
  `unknown_outcome` (read `schedule.list` with `host` before trying again).
- Schedule writes keep the pipeline's caller-side gate (`authorize_schedule_write`: live run, Plan refusal,
  recursive-schedule block, person approval for an approval-required caller). With `host` set it runs without the
  task id: the task lives on the other machine, which checks it; a `host` naming this machine reaches the local
  handler, which runs the full gate with the id again.

### Owning machine (`crates/goat2-host-core/src/mcp/remote_dispatch/peer_surface.rs`, new)

- Thread-scoped reads: `peer_readable_card`, then the local handler with that thread as its caller
  (`part5_ops::handle_host` for `thread.diff`/`worktree.status`, `extra_dispatch::handle_host` for
  `pull_request.*`, `McpHost::workspace_*` and `thread_turn_diff`).
- Schedule reads: full peer; `schedule.list` filters by `projectId` when given; `schedule.delivery_list` for any
  project; `scheduler.status` as locally.
- Schedule writes, full peer, under `callerRuntimeMode` (the ceiling):
  - `create`: `projectId` required and known here; a fresh thread per run in that project's folder, with the
    project's default model (or this machine's default) at the caller's runtime mode: the ceiling a
    `thread.launch` with `host` already runs under.
  - `update`: the task must exist; a change to what or when it runs (prompt, schedule, binding, enabling) is
    refused (`not_allowed`) when the task's effective mode (its bound thread's mode, or its creator mode) is above
    the ceiling, the local rule with the caller's mode; unbinding caps the creator mode at the lower of the two.
  - `delete`: the task must exist (any project, as a full peer reads them all).
  The request-building parts of `mcp_schedule_create`/`mcp_schedule_update` move into shared helpers so local and
  remote build the same request.

### Deferred: `terminal.*`

Terminal tools act on the calling thread's own terminals: `terminal.open` takes no `threadId` and handles are the
caller's. A remote route needs an ownership model (whose terminal a peer opens, how handles are scoped to a peer and
its calling thread) and a raw input path under the caller's mode with an opt-out; that is its own reviewed change.
Today a full peer reaches the same effect through `thread.send`/`task.create` with `host`, which run commands under
the caller's mode on that machine.

### Ratchet

`host-core-src-lines` has 28 lines of room. `bot/fast_tier.rs` (pure, about 288 production lines, no crate imports)
moves to `goat2-host-ports` with a one-line re-export; the wire table and decode live outside host-core.

### Tests (red first)

- `goat2-host-peer`: the variants' capability and write class, Voter/Phone refused; every table path has a
  capability in `MESH_CAPABILITIES`.
- `goat2-host-ports`: `RemoteSurfaceCall::decode` refusals.
- `goat2-host-core` owning side: a full peer reads `thread.diff`/`worktree.status`/`workspace.read` of a thread
  it did not launch, a worker is refused; schedules: full peer creates, lists, updates and deletes, a worker is
  refused, an update above the ceiling is refused, `bindToCurrentThread` is refused.
- `goat2-host-core` two hosts over `/mesh/rpc` (the Slice 1 `Loop` dialer): `workspace.read`, `thread.diff`,
  `schedule.create`/`list`/`delete` end to end; a peer without the capability answers `remote_outdated` with
  nothing sent.
- `goat2-host-mcp`: registry field checks with `host` (`machine` for `pull_request.list`).

### Gates (C)

`cargo test` for goat2-host-peer, goat2-host-ports, goat2-host-core (remote_dispatch and touched modules),
goat2-host-mcp, goat2-host-mcp-catalog, goat2-host-ws and the goat2-host `remote_dispatch_pen2` test;
`cargo check --workspace --all-targets`; `cargo clippy -D warnings` and `cargo fmt --check`; `pnpm check:ratchets`;
`node scripts/v1-lift.ts --check`; `scripts/check-discipline.ts`; C-Gate (xai/grok-4.7 xhigh), at most two rounds.

## Verification (branch tip on `origin/goat2` @ `4e1fe424ac`, this machine: Linux, 4 cores)

- Red: with the owner's schedule create storing no creator mode (`None`, which runs full-access) and with the
  calling machine's pre-send decode removed, `surface_tests` failed 2 of 3
  (`a_full_peer_manages_schedules...`: `left: None, right: Some(AutoAcceptEdits)`;
  `host_reaches_another_machines...`: `nothing was sent, left: 6, right: 3`); restored, all pass.
- `cargo test -p goat2-host-core --lib`: 1452 passed, 1 failed before its contract update
  (`thread_turn_diff_reads_checkpoints...` asserted `host` is refused on `thread.turn_diff`; it now asserts the
  argument decodes), then that test passes; surface + symmetry tests 10/10 after the C-Gate fixes.
- `cargo test -p goat2-host-peer -p goat2-host-ports -p goat2-host-mcp -p goat2-host-mcp-catalog`: all pass
  (goat2-host-mcp 187 with `a_remote_surface_path_with_host_runs_on_that_machine` through the MCP pipeline; two
  workspace bad-args lists drop the `host` case, now an argument).
- `cargo test -p goat2-host --test remote_dispatch_pen2 --test mcp_workspace --test mcp_schedule --test core_behaviour`:
  117 / 4 / 12 / 310 passed (pen2 includes `remote_surface::agent_reads_another_machines_files_and_schedules_with_host`
  over the real `/mesh/rpc` router, worker narrowing included).
- `cargo check --workspace --all-targets`: exit 0. `cargo clippy -p goat2-host-{peer,ports,core,mcp,mcp-catalog,ws,api}
  -p goat2-host --all-targets -- -D warnings`: exit 0. `cargo fmt --all --check`: exit 0.
- `pnpm check:ratchets`: exit 0, `host-core-src-lines` 170109 / 170313 (`bot/fast_tier.rs` moved to goat2-host-ports).
- `python3 scripts/v1-lift.py --check`: 0 problems. `node scripts/check-discipline.ts <merge-base> HEAD`: 0 findings.
- NOT RUN: live two-machine Pen 2 run (no second linked machine from this lane); covered by the in-process two-host
  `/mesh/rpc` tests. NOT RUN: macOS/Windows hosts (post-merge run on the other OS per review rules). NOT RUN: full
  `cargo test --workspace` (the PR's fast CI checks touched crates and reverse deps).

## Merge with `origin/goat2` @ `9036d9bec1`

- One conflict (the test `Fake` in `goat2-host-mcp` gained `call_busy` upstream): both methods kept.
- Wave B (#4826) lowered the `host-core-src-lines` cap to 165331, which put this branch at 165481 (+150).
  `push/sign.rs` and `push/credentials.rs` (pure, about 254 production lines) moved to `goat2-host-ports`
  (`ring` added to its manifest, already in the workspace), re-exported at `goat2_host_core::push::{sign, credentials}`:
  165227 / 165331.
- On the merged tree: `cargo check --workspace --all-targets` and clippy `-D warnings` exit 0; host-core lib 1441 passed;
  pen2 117, `mcp_schedule` 12, `mcp_workspace` 4; peer, ports, catalog pass; `push` tests 6 (ports) and 14 (core).
- Known red on the base, not this branch: `goat2-host-mcp` `goat_screen_run_metadata_and_screen_target_api_parity`
  (#4816 added `emulate`, `network`, `wsFrames`, `analyze` to `SCREEN_TARGET_API`; the test's method list in
  `origin/goat2` lacks them). It passed on this branch before the merge.

## Follow-ups

- `pull_request.list` `scope: "search"` with `machine` (full peers only, forge `host` kept, no thread impersonated).
- `terminal.*` with an ownership model (above), `schedule.run`, `workspace.write`, `worktree.list/inventory`,
  `project.create/update/clone/delete`, `stopCascade`, `surface.describe` with `host`.
- Webhook schedules from another machine need a way to set a signature without carrying its secret (a secret
  reference resolved on the owning machine).

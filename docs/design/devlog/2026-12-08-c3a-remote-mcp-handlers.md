# Remote MCP handlers (C-3a) and remote_update removal (C-3c)

## Goal

`task.cancel`, `thread.search` and `host.diagnostics` with `host` answered `not_supported ... is not available yet` for
every other machine (`core/mcp_ops/decisions_tasks.rs`, `thread_search.rs`, `attachments_requests.rs` at base
`d61e5c523a`). Wire each to the owning machine over Pen 2 with the local argument checks, keys and scope rules
(C-3a). Remove the `remote_update.*` agent tools and their executor plumbing, which production never configured
(`set_remote_update_executor` was called only from a test), in favour of the live `fleet_update_apply` path (C-3c,
owner decision D1, 2026-12-08). Lane `goat2_c3a_remote_mcp_3_handlers`; design audited before the build (Codex
`gpt-6.1-terra` high, three rounds, final PASS).

## C-3a: what changed

- `task.cancel` with `host`: runs the local preconditions first (reason and clientRequestId checks,
  `authorize_task_cancel`, the durable key with `host` in its arguments), then `remote_dispatch::task_cancel_remote`
  sends `PeerRpcBody::CancelThread` as the caller (`remote_dispatch.cancel/1`). The owning machine keeps checking
  that the caller launched the thread (`handle_remote_cancel`). The key is completed or released after an answer or a
  refusal before sending; a send whose answer was lost keeps it reserved, so a retry answers `outcome_unknown` and
  sends nothing. An older peer is refused (`remote_outdated`) before sending: its stop is not a cancel.
- `thread.search` with `host`: the same argument checks as a local search, then `Host::search_peer_threads` runs the
  query on that machine's index over `/mesh/search` (`search_threads/1`), with the index's peer client or, when
  federated fan-out is off, a direct `PenPeerSearchClient`. A project id is a project of one machine, so a remote
  search needs `projectId` (on that machine) or `allProjects: true`; a bot's default (all projects) is kept and
  `allProjects: false` is refused. Pages come from the peer's first 1,000 matches (no offset on the wire).
- `host.diagnostics` with `host`: new `PeerRpcBody::HostDiagnostics` (`remote_dispatch.diagnostics/1`, peer access
  `RemoteDispatch`, not an agent write). Log filters only; `rescanStrays`/`rescanStorage` are refused for another
  machine. The owning machine checks the options again and redacts its answer (success and error) with its own
  values before it leaves; the asking machine redacts with its own values too.

## Decisions

- Fence: the remote cancel checks the caller's run live before the network and does not hold the fence across it,
  as `thread.stop`/`thread.interrupt` with `host` do (`remote_control.rs` `stop_remote`); the brain stamp is taken
  after the handshake, right before the send. The audited design said "hold the guard through the RPC"; the house
  pattern was kept so a slow peer never blocks the caller's own run.
- Keys without a data dir (`Keys::Memory`, tests only) record nothing, as for a local cancel; a production host has
  a durable store or refuses keyed calls (`Keys::Unavailable`).

## Verification

- Red on base (source changes reverted, tests kept): the 6 tests in
  `crates/goat2-host/tests/remote_dispatch_pen2/remote_mcp_c3a.rs` fail, each with
  `not_supported ... is not available yet`.
- Green on the branch: those 6, `goat2-host-core` `remote_diagnostics_tests` (2) and the `goat2-host-peer` access
  test pass.

## C-3c: what was removed

The `remote_update.*` agent tools (status, pre_stage, apply_staged_restart, rollback) and everything behind them:
`RemoteUpdateCoordinator` and the dispatcher (`crates/goat2-host-mesh/src/remote_update.rs`,
`remote_update_dispatch.rs`), the fail-closed `DefaultRemoteUpdateExecutor` with `Host::set_remote_update_executor`
(called only from a test), the local HTTP/WS router merged in `crates/goat2-host/src/server.rs` (no app called it), the
Pen route `/mesh/remote_update` with `remote_update/1` (never advertised, since no executor was ever configured), the
`WsHost::remote_update*` methods, the catalog entries (the engine allowlists regenerated with
`node scripts/mcp-catalog-codegen.ts --write`), the policy, circuit and outside-client lists, and the
`/ws/remote-update` HTTP guard label. Fleet updates keep working through `fleet_update_apply` /
`fleet.update_report`, gated by `PeerCapability::RemoteUpdate`, which stays.

`ssh.host_prepare`, `ssh.host_add` and `ssh.host_forget` borrowed the remote update authorization for "top-level owner
thread only"; `authorize_ssh_host_write` now checks the same thing directly (same `PermissionDenied` / `not_allowed`).
A host that ran the coordinator keeps its `remote-update-state.json` in the data dir; nothing reads it.

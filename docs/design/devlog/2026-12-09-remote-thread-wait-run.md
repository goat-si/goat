# Remote thread.wait waits for a run to end on the other machine (lane goat2_remote_thread_status_and_wait_parity)

## Goal
Backlog P2 "Let thread.status and thread.wait reach remote threads like thread.read"
([P2](../../backlog/P2.md)): remote `thread.read`, `thread.status` and `thread.wait` follow one authorization rule
and all three reach the machine that holds the thread, as in GOAT 1, where each forwards to the remote host's own tool
(`apps/server/src/mcp/HostThreadsMcpService.ts:639`, `:729-760` @ `0356c495278`).

## Baseline & Audit Evidence
Base `1eb73575367306425f3bb7321e32deb6357e8de4` (`origin/goat2`, 2026-12-09).

- Read: the peer accepts the launcher's origin binding, else a full peer's `RemoteThreads` grant
  (`crates/goat2-host-core/src/mcp/remote_dispatch/peer_thread_ops.rs` `handle_remote_read_options`).
- Status: already the same rule (`handle_remote_status`), since `7a93c9d390` (cross-thread messaging), after the
  backlog audit was written; covered by
  `a_thread_messages_reads_and_checks_a_thread_it_did_not_launch_on_another_machine` (full peer allowed, worker
  `not_authorized`). No code change needed.
- Wait: reply mode (`afterSeq`, `inputId`, `returnReply`) was forwarded behind `remote_dispatch.wait_reply/1`; any
  other remote wait answered `not_supported` (`crates/goat2-host-core/src/core/mcp_ops/thread_read_wait.rs`), and the
  peer refused a `WaitThread` frame without reply arguments as `invalid_params`.

## Decisions
- One frame, new capability: the run wait reuses `PeerRpcBody::WaitThread` (its `ThreadWaitArgs` already carry
  `runId` and `untilDelegatedWorkSettled`) and is sent only to a peer that advertises `remote_dispatch.wait_run/1`
  (`crates/goat2-host-peer/src/peer.rs` `MESH_CAP_REMOTE_WAIT_RUN`). An older peer gets no frame and the caller a
  `remote_outdated` refusal that says to update it, or to use a reply wait when that peer has one. The wire enum does
  not change.
- Same authorization as read and status on the peer (`handle_remote_wait`): origin binding, else `RemoteThreads`.
- Bounded: the caller clamps `timeoutMs` to its `max_wait`, the peer clamps again to its own, and the RPC deadline is
  the wait plus GOAT 1's 60 s answer margin (`REMOTE_WAIT_ANSWER_MARGIN`), so silence past that is `host_unavailable`.
- The caller keeps its local behavior: the run slot is parked while the peer waits, and a person's follow-up promotes
  the wait to the background as for a local run wait; a promoted wait wakes the caller only for a completed or failed
  run (`remote_control.rs` `thread_wait_remote`).
- Peer side only watches: `Host::run_wait_on(None, ..)` runs the shared run-wait body (`runId` lookup in the log,
  `untilDelegatedWorkSettled` across the target's busy children) through `peer_wait_run_end`, which parks and
  registers nothing. The log-watch future was split out of `wait_run_end` (`run_end_watch`, `waits.rs`) unchanged.
- Cancellation: `WaitThread` is not in the list of peer RPCs that finish after their stream closes
  (`crates/goat2-host-ws/src/ws/peer/rpc.rs` `is_mutating_peer_rpc`), so a caller that gives up or disconnects drops
  the peer's watch with it.

## Verification
Failing first on the base (production code unchanged, new tests only): 4 of 4 failed, each on `not_supported`
(`cargo test --locked -p goat2-host --test remote_dispatch_pen2 -- run_wait reply_wait mixed_version_peer_without_lineage`).
After the change: 4 of 4 passed. New and changed tests:

- `crates/goat2-host/tests/remote_dispatch_pen2/run_wait.rs`: status through the `RemoteThreads` grant; a wait that
  times out on the peer's own deadline; a wait on `runId` that resolves when the run ends there; `run_not_found`; a
  worker member refused status and wait; a scripted peer that drops the stream mid-wait (`host_unavailable`,
  retryable) and sees the stream close when the caller's wait is aborted. No sleeps: the scripted peer reports each
  frame on a channel, read with a 10 s bound.
- `mixed_version_peer_without_lineage_capability_receives_strict_v1_launch_frame`: a run wait to a peer without the
  capability is `remote_outdated` and sends no frame.
- `reply_wait.rs`: the plain remote wait that pinned `not_supported` now gets the peer's `timeout` answer.
- `crates/goat2-host-peer/src/rpc.rs` `run_wait_thread_wire_round_trips_and_is_gated_by_its_capability`.

Gate results are in the PR description for the pushed head.

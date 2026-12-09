# Control record in the fleet snapshot and the disk-backed 3-voter failover (P4-15, W9-1)

## Goal
The fleet snapshot tells every client who leads the replicated control record, which machine is
Home, the voter set, the term and whether a majority answers (P4-15). The host's control-plane node
keeps its Raft log in `DiskLogStore`, and a three-voter cluster survives losing its leader: a new
leader is elected, and the old leader restarts from its own control folder and rejoins with every
committed entry (W9-1).

## Baseline & Audit Evidence
Baseline `origin/goat2` at `2d63fffcb1` (2026-12-09).

- Inferred from code: the host already opens `DiskLogStore` + `StateMachineStore::open` for its node
  (`crates/goat2-host-mesh/src/control_plane/handle.rs`, `ControlPlaneHandle::start_with_dialer`).
  The gap was proof at the host layer: `control_plane/tests.rs` failed over three handles but never
  restarted the old leader; `crates/goat2-control/tests/failover.rs` restarts a voter from disk only
  inside the turmoil simulation and only after a purge.
- Inferred from code: `apps/web/src/fleet/fleetControlMeta.ts` already reads an additive
  `FleetSnapshot.controlPlane` and `FleetSnapshot.home`, but the Rust contract had neither field, so
  no host sent them.

## Decisions
- New contract module `crates/goat2-contracts/src/fleet_control.rs`: `FleetControlPlane` (state,
  term, leaderNodeId, homeNodeId, voterNodeIds, hasQuorum, raftServiceHealthy, superseded, error)
  and `FleetHome` (nodeId, voterCount, voterNodeIds, healthy). Both fields on `FleetSnapshot` are
  optional and absent-only (null is refused, like `relay` and `alerts`). Older readers ignore them;
  an older snapshot reads and writes unchanged.
- The state is an `open_enum!`, so a state a newer build adds reads as `Unknown` instead of
  failing the whole snapshot. The words are the web reader's (`healthy`, `no_leader`,
  `quorum_lost`, `reconnecting`, `superseded`, `failed`).
- Machine ids are device ids (`MachineRef.nodeId`), so the web matches them to machine rows. The
  numeric Raft id stays out of the contract.
- `FleetHome` follows the shape of the web's existing fixtures (`voterCount` required, ids optional).
- `WsHost::fleet` is synchronous, so the host reads without waiting: `ControlNode::metrics_view`
  reads openraft's latest metrics, and `ControlNode::try_read` reads Home without blocking (the
  handle keeps the last Home read for when an apply holds the state). The leader-freshness and
  CheckQuorum rules moved into helpers shared with `ControlNode::status`, so both agree.
- `hasQuorum` is sent only by a leader (only it can tell); a disabled or stopped record sends
  neither field.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_part8_p415_w91_control_plane_disk_raft` | Part 8 P4-15/W9-1 lane | contract, control node, host-mesh, host-core glue, tests | see PR |

## Verification Proofs
- `cargo test -p goat2-contracts --test fleet_control_plane_contract`: failed to compile before the
  contract existed (missing types and fields); passes after.
- `cargo test -p goat2-host-mesh --lib control_plane`: 15 passed, including
  `three_voters_on_disk_fail_over_and_the_old_leader_rejoins_with_every_committed_entry`.
- Mutation check: with the host's `DiskLogStore::open` swapped for `MemLogStore::default()`, the
  failover test fails at "the restarted voter re-applies its log from disk"; reverted after.
- `cargo test -p goat2-host-core --lib -- control:: bot::pool`: 83 passed, including
  `fleet_snapshot_carries_the_control_record_while_it_runs`.
- `cargo test -p goat2-contracts`, `-p goat2-control` (105 unit, 22 turmoil failover), `-p goat2-fleet`
  (99), `-p goat2-host-ws` (257): all pass. The failover test passed 10 of 10 sequential runs.
- `cargo clippy` on goat2-control, -fleet, -contracts, -host-core, -host, -host-mesh, -host-ws
  (`--all-targets -D warnings`), `cargo fmt --check`, `pnpm check:ratchets`,
  `node scripts/check-discipline.ts origin/goat2 HEAD`, `pnpm -r typecheck` and the web fleet/Home
  vitest files (25 files, 185 tests): clean.
- Review (Codex xai/grok-4.7, read-only): no P0/P1. Its P2 (serde refused a `home.voterCount` that
  disagrees with its ids while the schema and the web accept it, so one odd Home would drop the whole
  snapshot) is fixed: the count is bounded, not tied to the ids.
- Unrelated and already broken: `goat2-host-mesh`
  `pen_dial::tests::a_short_write_can_be_followed_by_shutdown_at_once` hangs on this Mac when run
  alone (pure UnixStream pair, no code this change touches); the rest of the crate's lib tests pass
  with it skipped (187 passed).
- NOT RUN: full CI workflow `lane=full`; Windows and Linux runs of the new tests.

## Open Gaps
- The fleet feed wakes on host status changes, so a leader change shows up on the next host status
  tick, not at once. A wake on the control record's metrics would make it immediate.

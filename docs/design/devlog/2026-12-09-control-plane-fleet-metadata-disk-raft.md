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
- `cargo test -p goat2-host-core --lib fleet_snapshot_carries_the_control_record`: passes.
- Remaining gate results are listed in the PR body.

## Open Gaps
- The fleet feed wakes on host status changes, so a leader change shows up on the next host status
  tick, not at once. A wake on the control record's metrics would make it immediate.

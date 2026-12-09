# Fleet P4-17: measured heavy slots and lost-machine placement failover

Base: `origin/goat2` `b3a2e624ee`. Branch: `goat2_part8_p4_17_fleet_heavy_slots`.

## Problem

`crates/goat2-fleet/src/lib.rs` `host_sample` wrote `heavySlots: 0` for every machine, so the fleet feed and
placement never saw how much heavy work a machine held beyond its running count. Separately, `machine.placement`
(`crates/goat2-host-core/src/control/machine.rs`) marked every remote machine with a cached `PeerHostStatus` as
reachable. A machine that went offline, whose host stopped answering or that needs an update keeps its last status
cached, so it kept being recommended from stale numbers. `host.status {placement}` already filtered by the fleet's
Online state. When nothing was eligible, both surfaces returned an empty `eligible` list with no summary of why.

## Change

- `goat2-fleet` `host_sample(.., active_work)`: `heavySlots` is the scheduler's active gauge
  (`Scheduler::watch_active`: admitted runs, runs parked on a child wait included, plus workspace preparations in
  flight), never below `admission.running`, saturating at `u32::MAX` (`goat2_fleet::heavy_slots`).
- `goat2-fleet` placement: `PlacementCandidate.heavy_slots`; busy work = max(running, heavy slots) drives the score
  penalty (1.5 per slot, as for running) and the tie-break after load. The fixed-cap check (`at_capacity`) stays on
  running + pending: the target's scheduler frees a parked run's slot, so parked work does not fill `max_runs` there
  (review round 1, P2).
  `RankedCandidate.heavy_slots`; `PlacementRanking::no_eligible_host()` gives `no_eligible_host` with per-reason counts.
- `goat2-contracts` `HostSample`: the reader defaults a missing `heavySlots` to 0; the writer always sends it and the
  generated schema and TS types are unchanged.
- `goat2-host-core`: `remote_placement_candidate` takes reachability from the fleet's Online state (the set
  `host.status` uses); a machine with no cached status must also be connected. `placement_ranking_json` is shared by
  `machine.placement` and `host.status {placement}` and adds `heavySlots` per eligible entry and `noEligibleHost`
  (`{code, candidates, reasons}`) when nothing is eligible. The fleet feed, `host.status` and the local placement
  candidate read the live scheduler gauge.

## Verification

Failing first (each new test run against the old behaviour, then the fix restored):

- `goat2-fleet` `heavy_slots_follow_the_heavy_work_the_host_holds` with `heavy_slots: 0`: `left: 0, right: 4`.
- `goat2-contracts` `host_sample_from_a_peer_without_heavy_slots_reads_as_zero_and_is_written_back` without the reader
  default: panics at the parse (`rc1_machine.rs:271`).
- `goat2-host-core` `a_lost_machine_with_a_cached_status_is_skipped_and_the_next_one_is_placed` with the old
  `reachable: true`: recommends the lost machine (`left: Some(Some("fast")), right: Some(Some("steady"))`).

Review: Grok 4.7 read-only, round 1 PASS (no P0/P1); its P2 (cap) and P3 (cached unlinked-online cases) are fixed.

Gates on the final head are listed in the PR body.

NOT RUN: live two-machine mesh with a real disconnect (covered by the candidate builder test), full CI.

## Follow-up: saturated hosts (branch `goat2_p417-fleet-heavy-slots`, base `origin/goat2` `32c2eb4c6e`)

Re-audit of the P4-17 brief on the new base: measured `heavySlots` and the lost-machine skip are in (#4685,
`fb44541de7`); the remaining `heavy_slots: 0` literals in `goat2-host-core` sit only on unreachable, unsupported and
not-queried candidates, which placement never ranks. Placement attempts keep an unknown attempt pinned to its lost
target (`placement.rs` `place`/`recover`/`settle`), so nothing is double scheduled; no change there.

Gap: `PlacementCandidate.pending` (`HostAdmission.waiting`) was read only by the fixed-cap check, and GOAT 2 has no
fixed cap by default. `Scheduler::hold_new_runs` (restart recovery, bounded update holds) queues every new run while
the pressure level can stay ok, so a held host reported running 0, low load, and ranked first: heavy work went there
and queued.

Change (`crates/goat2-fleet/src/placement.rs` only; `goat2-host-core/src` untouched):

- ranking sorts by queue length first, ahead of pressure (elevated pressure does not hold admission; critical is
  excluded): a host with no admission queue always ranks before a host that queues, and among queuing hosts the
  shortest queue first. Never an exclusion: when every host queues, one still takes the work. GOAT 1 differs on
  purpose: its single score weighs queued threads like running ones against load and +200 for elevated
  (`apps/server/src/fleet/pressure/pressureModel.ts:728`), because it had no admission hold to detect.
- busy work = max(running, heavy slots) + queued runs, so a queue also lowers the score (1.5 per run).
- each eligible entry of `machine.placement` / `host.status {placement}` carries `waiting`.

Failing first: `a_host_holding_queued_runs_ranks_after_every_host_without_a_queue` on the old ranking recommended the
held host (`left: Some(Some("a-held")), right: Some(Some("b-working"))`).

A-Gate (Grok 4.7 xhigh, read-only): FAIL with one P1, a boolean "has a queue" key cannot rank the shortest queue
first (the draft already compared the count). P2: an ok held host still beat an elevated host with an empty queue;
fixed by putting the queue key ahead of pressure (red first: recommended `d-held-ok` over `e-elevated`). P2 kept as
is: a peer that sends no `admission` falls back to `threads.queued` (queued thread cards) for `pending`; that
older-peer path also feeds `host.status` entry ordering, where queued threads are meant to count, and current peers
always send `admission`.

C-Gate (Grok 4.7 xhigh, read-only, on `33bd0981fb`): PASS, no P0/P1. Fix-forward P2: a host in `hold_new_runs`
with nothing queued yet still reports `waiting: 0`, so the first heavy launch during a hold can still go there;
closing it needs a hold flag on `HostAdmission` (contract plus host-core), a separate slice.

Gates on this branch: `cargo test -p goat2-fleet -p goat2-host-mesh` (`RUST_TEST_THREADS=4`, 104 + 196 passed, 1
ignored), `cargo test -p goat2-host-core --lib -- placement host_status` (18 passed), `cargo clippy -p goat2-fleet
-p goat2-host-mesh --no-deps --all-targets -D warnings`, `cargo fmt --all --check`, `cargo check --workspace
--all-targets`, `pnpm check:ratchets`, `scripts/v1-lift.py --check` (0 problems), `scripts/check-discipline.ts`
(0 findings); `goat2-host-core/src` diff: 0 lines.

NOT RUN: full CI, live mesh with a host in an admission hold.

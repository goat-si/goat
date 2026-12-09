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

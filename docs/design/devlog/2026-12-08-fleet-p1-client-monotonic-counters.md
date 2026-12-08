# FLEET-P1-CLIENT-MONOTONIC-COUNTERS: Plane ① client counters and one count source per machine

## Goal
A fleet machine whose host reports its thread counts shows exactly those counts on Mobile and Web: a finished run
drops to 0 at once, a detached link or unloaded cards do not change the count, and an out-of-order host update never
moves it backwards. Clients share one Plane ① counter model (monotonic reducer, freshness `live`/`recent`/`stale`,
fleet aggregate) in `@goat2/client`, ready for the host's `storeEpoch`/`counterSeq`/completed fields
(FLEET-P0B-P1) with no client migration.

## Baseline & Audit Evidence
Baseline `9b5825bc41` (`goat2_fleet_p0a_summary_work_fix`, PR #4487, which carries running/waiting into
`FleetMachine.work`). Inferred from reading code at the baseline unless marked.

- apps/mobile/src/features/fleet/fleetModel.ts:452-453 floored each machine's counts with
  `Math.max(loaded, hostCounts)`: loaded cards that still said running kept the count high after the host reported
  0, and over-counting cards lifted it above the host's.
- apps/mobile/src/features/fleet/useFleetMachines.ts `applyHotShellSummariesToNonLiveMachines` replaced any 0 on a
  non-live machine with the cached hot-shell count, a second way to stay high after the host reported 0.
- apps/mobile/src/features/fleet/useFleetMachines.ts `fleetSnapshotEnvironments` took every work frame as is, so an
  older frame arriving late regressed the counts.
- Web has no count floor to replace (its `Math.max` calls under apps/web/src/v1/components/fleet are layout math).
- Observed (red run, commit `e0b7ced4d0`, `vp test run` on useFleetMachines.test.ts): 5 of 5 new cases failed:
  running stayed 1 after the host said 0; 3 loaded cards lifted host running 2 to 3; the hot-shell cache lifted host
  0 to 3; an out-of-order `counterSeq` 6 regressed running 3 to 1; 1,000 attach/detach cycles made 1,999 count
  changes.

## Decisions
- packages/goat2-client/src/fleetCounters.ts holds the model. `applyMachineCounterUpdate` replaces an entry whole or
  keeps the previous one (same object); counts are never combined. Order: a different `storeEpoch` (both present)
  is adopted; within one epoch both-sequenced updates need `next.counterSeq >= prev.counterSeq`; an update with no
  counter fields (a host before FLEET-P0B-P1, or one downgraded to such a build) is accepted as the host's latest; an
  unsequenced update in a sequenced store's epoch is rejected because it cannot be ordered.
- `resolveAuthoritativeMachineCounts` returns the host's counts whenever the host reports them and the loaded counts
  only when it reports none (the local environment, hosts before work counts).
- Mobile keeps one session counter store; a work object is reduced once (a WeakSet of applied objects), so a
  re-render is not a new arrival and `receivedAtMs` stays the arrival time. Summaries computed from host counts carry
  `hostCounted`, and the hot-shell merge leaves them alone.
- `machineCountsOfWork` reads the Plane ① fields from `FleetMachineWork` when present and drops malformed ones; they
  ride on `FleetEnvironmentInput.hostCounts`. No screen renders completed/failed counts or freshness yet.
- Review round 1 (Codex gpt-6.1-terra xhigh, 2 P1 + 2 P2, all fixed; red cases committed first in `4c3eedea88`):
  - P1: the paired host's own `work` was skipped, so loaded cards drove its row. Its work now becomes the transport
    row's `hostCounts`.
  - P1: the compact summary feed dropped counter fields (`fleetMachineOfSummary`) and `sameFleetMembers` ignored
    counter-only changes, so `FleetInterestSession.update` did not publish seq 10 and a later stale seq 7 won.
    Summaries now carry the fields (`machineCounterFields`) into `work`, and any counter field change compares
    changed.
  - P2: a delayed frame of an older epoch was adopted as a "new" epoch. The store keeps the last
    `RETIRED_EPOCHS_KEPT` (8) epochs per key and rejects them; this assumes the host never reuses an epoch id.
  - P2: the session store kept every key forever. `fleetSnapshotEnvironments` drops keys no snapshot lists.
- Review round 2 (same reviewer, 2 new P1, both fixed; red cases committed first in `0ed32b313b`):
  - P1: a legacy update without an epoch between two updates of one epoch retired that epoch and froze the counts.
    Only a move to another present epoch retires the old one now.
  - P1: reducing at render missed bursts: `FleetInterestSession` replaces its snapshot on every frame, so seq 10
    then a stale seq 7 before one render left only seq 7. `orderFleetMachines` now orders every frame inside
    `FleetInterestSession.update` (packages/v1/client-runtime/src/goat2/fleetInterest.ts) before it publishes, for
    both the compact and the whole-fleet feed; the render-time reducer in Mobile stays as the per-row store.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fleet_p1_client_monotonic_counters` | FLEET-P1-CLIENT-MONOTONIC-COUNTERS lane | client counters, Mobile wiring | see PR (2026-12-08) |

## Verification Proofs
See the PR description for commands and results on the final head.

## Open Gaps
1. Field names `storeEpoch`/`counterSeq`/`completed`/`completedUnread`/`failed`/`total` on `FleetMachineWork` are
   this lane's assumption until FLEET-P0B-P1 lands the host contract; if the host names differ,
   `machineCountsOfWork` is the one place to change.
2. Freshness and `aggregateFleetCounts` have no UI consumer yet; the stale/recent display belongs to the Plane ① UI
   slice.
3. Web does not read `FleetMachine.work` counts at this head (no `work.running`/`.attention` read under apps/web/src
   outside tests); when Web shows per-machine counts it resolves them through `resolveAuthoritativeMachineCounts`.

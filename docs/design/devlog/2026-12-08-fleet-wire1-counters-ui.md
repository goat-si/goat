# FLEET-WIRE-1-COUNTERS-UI: #4495 ThreadCounters end-to-end on Mobile and Web

## Goal
The host's authoritative `ThreadCounters` (#4495, nested `counters` on `FleetMachineWork` and `FleetMachineSummary`)
drive the machine counts on Mobile and the Web sidebar's status headers, in `(storeEpoch, counterSeq)` order, so a
link attaching or detaching never moves them and both clients show the same counts at the same counter position.

## Baseline & Audit Evidence
Baseline `origin/goat2` `c8001b1a3a` (#4495 landed as `8e7c7ba2d2`, #4492's client model before it).

- packages/goat2-client/src/fleetCounters.ts `machineCounterFields` read flat `storeEpoch`/`counterSeq`/`completed`
  fields that no host sends; the host nests them in `counters` (crates/goat2-fleet/src/work.rs `work()`,
  crates/goat2-host-ws/src/ws/feeds_fleet.rs `project_fleet_summary`). On the real wire every update was "legacy", so
  the counter order never ran on Mobile or in client-runtime's `FleetInterestSession`.
- Web's `HostClient` published every `fleet` snapshot as is, and the status view's `Needs you`/`Running`/`Idle`
  headers counted loaded rows, so remote machines' counts moved with every link attach/detach.
- Observed red (commit `eed7d77d7d`): @goat2/client 7 failed; client-runtime 1 failed; Mobile 4 failed (3 existing
  ordering tests fail as soon as their input uses the nested wire shape); Web `HostClient` regressed to the
  out-of-order `counterSeq` 11 after 12, and the sidebar module did not exist.

## Decisions
- One shared wire scenario, `@goat2/client/testing/fleetCounters` (in-order step, lower `counterSeq`, new
  `storeEpoch`, late frame of the retired epoch), replayed by @goat2/client, client-runtime, Mobile and Web; each
  asserts the same expected `ThreadCounters` per frame.
- `threadCountersOf` takes the counters whole or not at all (one tally at one counter position); hosts before #4495
  keep their top-level running/attention. `orderFleetMachines` writes the held counters back nested;
  `sameFleetMembers` compares them; `MACHINE_COUNTER_FIELDS` (no consumer outside @goat2/client) is removed.
- Mobile rows keep using host counts (no floor) and now carry the whole tally as `hostCounts`.
- Web: `HostClient` orders each fleet snapshot through its own counter store before publishing. The status view
  counts online, non-cached remote machines with counters by their host (`hostCountedRemoteMachines`) and this
  machine and legacy hosts by loaded rows, only over the whole list (a project scope narrows rows, the host counts its
  whole machine). `Idle` shows no number when a host-counted machine is in the count: the host keeps no idle tally.
  With no identified local machine nothing is host-counted, so this machine is never counted twice.
- Host counts cover every thread of that machine (pinned, snoozed and subagent children included), so a host-counted
  header can be higher than the rows listed under it; that is the authoritative count the request asked for.

- Review round 1 (Codex gpt-6.1-terra xhigh, approve, no P0/P1, 2 P2):
  - P2 fixed (red first): a legacy or malformed frame between two sequenced ones erased the sequence, so a delayed
    lower `counterSeq` of the same epoch won again. The counter store now keeps each key's highest
    `(storeEpoch, counterSeq)` apart from the held counts.
  - P2 left as an open gap (below): host counts are machine-wide, sidebar sections list unpinned, unsnoozed roots.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fleet_wire1_counters_ui` | FLEET-WIRE-1-COUNTERS-UI lane | TS client, Mobile and Web counters | see PR (2026-12-08) |

## Verification Proofs
See the PR description for commands and results on the final head.

## Open Gaps
1. Completed/failed/unread counts reach Mobile summaries (`hostCounts`) and Web snapshots but no screen renders them yet.
2. Freshness (`counterFreshness`) is not shown; an offline or cached machine falls back to its loaded rows on Web.

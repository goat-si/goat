# Fleet P0-A: summary feed keeps machine work counts

Base: `origin/goat2` `4440a1830d`. Branch: `goat2_fleet_p0a_summary_work_fix`.

## Problem

The host's `subscribe_fleet_summary` frames carry `running`, `waiting`, `threads` and `agents` per machine
(`crates/goat2-host-ws/src/ws/feeds_fleet.rs` `project_fleet_summary`), but `fleetMachineOfSummary` in
`packages/goat2-client/src/fleet.ts` dropped them. Every machine on the summary feed therefore read as idle:
`fleetMachineBusy` returned false, `visibleFleetMachines` held only the first 8 machines by node id (busy machines past
slot 8 never had their cards relayed), and the phone's `fleetSnapshotEnvironments` never set `hostCounts`.

## Change

`fleetMachineOfSummary` now sets `work: { running: running ?? 0, attention: waiting ?? 0, agents: [] }` when either
count is present, and leaves `work` out when both are absent (unknown is never shown as a measured 0). The summary
carries only an agent count, so `work.agents` has no rows. `sameFleetMembers` already compares `work.running`,
`work.attention` and busy state, so `FleetInterestSession.update` re-ranks on the delta that changes a count; no change
was needed there. Web reads the whole-fleet feed (`subscribe_fleet`) and has no summary consumer.

## Verification

Red first (commit `32cad8de12`), then fix:

- `packages/goat2-client`: `pnpm exec vitest run` 94/94; new cases cover the projection and promotion past slot 8 through
  `fleet_summary` and `fleet_delta`.
- `packages/v1/client-runtime`: `pnpm run test src/goat2/` 519/519; new case: a `fleet_delta` flipping `running 0 -> 1`
  holds the machine `visible` and demotes the eighth idle one, and back.
- `apps/mobile`: `pnpm exec vitest run src/features/fleet` 15/15; new case: summary-feed counts reach `hostCounts`.
- Typecheck exit 0 in `packages/goat2-client`, `packages/v1/client-runtime`, `apps/mobile`, `apps/web`;
  `pnpm run check:ratchets` exit 0; `node scripts/check-discipline.ts` 0 findings.

NOT RUN: full CI, live phone against a summary-feed host.

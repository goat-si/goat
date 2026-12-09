# Fleet: a machine switched Off reads as switched off (#4778)

Base: `origin/goat2` @ `c05ee1f4a0`. Class C2 (web Fleet UI + adapter state).

## Problem

A paired machine whose connection switch is Off (`status.enabled === false`) shows a green dot, `—` running and
`Syncing…` forever in the Fleet machines table, counts as online in the header line and the Online filter, and keeps
`runningKnown` false so the fleet running total never shows.

Root cause: `crates/goat2-host-mesh/src/pen_links/fleet_rows.rs` `fleet_machines` derives `state` from Pen presence.
A disabled machine has no link (`set_machine_enabled(false)` detaches it), so it falls through to
`m.info.online => MachineState::Online`. The switch is reported separately in `status.enabled`. Host status probes skip
disabled machines (`host_status.rs`, `machine_enabled != Some(true)`), so no sample or work arrives and the web reads
it as an online machine still syncing.

## Decision

Fix it in the web Fleet layer, keyed on `status.enabled === false`, so it works with every host version already in a
mesh. The host's `state` keeps meaning presence; changing it (or adding a `MachineState` variant) is a wire contract
change for every consumer (MCP `host.status`, placement, Settings, pickers) and is out of this C2 slice.

One helper, `fleetMachineState(status)` in `fleetHelpers.ts`, returns `"switched_off"` when `enabled === false`
and `status.state` otherwise. Every Fleet reader of `status.state` goes through it:

- `fleetAdapter.ts`: `machineOf` `answering` is false for a switched-off machine (out of totals, `runningKnown`,
  `attentionKnown`); `connectionOf` returns the existing `Switched off` connection.
- `FleetScreen.tsx`: `dotOf` / `sidebarDotOf` grey (`DOT.off`), `machineLine` `fleet.status.switchedOff`,
  `summaryLine` counts it under "off".
- `fleetHelpers.ts` `machineMatchesStatusFilter`: Offline, never Online.
- `FleetMachineSessionsPanel.tsx`: status `Switched off`, treated as offline (no sessions or running metric).
- `FleetMachinesTable.tsx` path cell: no path for a switched-off machine.

Turning it back On: `enabled` becomes true and the host's `state`/`link` drive the row again (connecting, then
online/syncing, then counts), so no extra client state is needed.

## Plan audit (Terra xhigh, round 1): no P0/P1

Folded P2s: a switched-off machine's sample and work are from before the switch, so the adapter drops them
(`samples`, `entries`, heat `NO_FLEET_HEAT`, `runningKnownIds`, running/attention/agents 0). That keeps it out of
Analysis, heat, busy sorting and the Needs attention filter, and lets the table show "Switched off" instead of dimmed
bars. Refused / `!live` keep precedence (tested).

Left as is (P2): right after turning a machine back On, the host can send one `online` row with `cached: true` from
its last status before a fresh one arrives (`fleet_rows.rs` `cached`); Fleet reads those counts as it does for any
cached online row today. The link connects within one status round, so the window is short.

Out of scope, follow up: Settings > Machines (`MachinesSettingsPage.tsx`) and the New Thread picker
(`newThreadMachines.ts`) read `state === "online"` too and still treat a switched-off machine as online/available.

## Verification plan

- Red first: `fleetAdapter.test.ts` cases for a disabled online machine (answering false, totals and
  `runningKnown` unaffected, connection label, `machineLine` "Switched off", filter Offline) and re-enabled.
- `vitest run src/v1/seam/goat2/fleet`, `pnpm -r typecheck`, `pnpm check:ratchets`,
  `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD`.
- Playwright before/after captures of an Off row next to an On row.


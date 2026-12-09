# Switched-off machines outside Fleet: Settings > Machines, New Thread picker (#4778 follow-up)

Base: `origin/goat2` @ `95d7eba3ee` (includes #4781). Class C2 (web UI state, no wire change).

## Problem

#4781 made Fleet read a machine whose connection switch is Off (`status.enabled === false`) as switched off through
`fleetMachineState(status)` (`apps/web/src/v1/seam/goat2/fleet/fleetAdapter.ts`). The host still sends such a machine
as `state: "online"` while Pen sees it (`crates/goat2-host-mesh/src/pen_links/fleet_rows.rs`), but this host keeps no
link to it and probes nothing. Every other web reader of `status.state` still trusts the raw state:

- Settings > Machines (`settings/MachinesSettingsPage.tsx` `machineStateText`, `dotOf`, `remoteSubtitle`,
  `localSubtitle`): the row reads "Online" with an online dot.
- New Thread picker (`v1/seam/goat2/newThreadMachines.ts` `rowOf`): the row is `available`, selectable, sorted with
  the reachable machines, asked for its projects, and `machineStatusText` says "Online".
- Settings scope picker (`settings/settingsScope.tsx` `toScopeMachine` `online`).
- Home voters (`settings/machines/MachinesSubpages.tsx`): label "Online".
- Online counts: `bot-home/connectStatus.ts` `countMachines`, `settings/bot/linkCards.tsx`,
  `settings/AccountSettingsPage.tsx`.
- Bot home computers (`bot-home/BotOverviewComputers.tsx` `stateKind`), Routing scope (`fleet/RoutingMachineScope.tsx`
  `openable`), artifact offline flag (`artifacts/artifactMachines.ts`), strain warnings (`v1/seam/goat2/hostLoad.ts`
  `liveSample`), Add a machine member `online` (`fleet/useAddMachine.tsx`), bot dock offline cause
  (`bot-home/BotModelDock.tsx` `OFFLINE_STATES`).

Already correct: `usage/usageSources.ts`, `usage/UsageMode.tsx` (skip `enabled === false`), `fleet/FleetMode.tsx`,
`MachinesSettingsPage.tsx` peer-connect and remote pick (check `enabled !== false`), `fleet/MachineConnection.tsx`.
Local-only readers (`RailAccountMenu.tsx`, `AccountSettingsPage.tsx` blocked/update, `MachineControls.tsx` "now")
read this machine, which has no switch.

## Plan

1. Move `fleetMachineState` and `FleetMachineState` to `apps/web/src/fleet/machineState.ts` (outside the v1 seam so
   Settings, bot home and usage can import it) plus `machineOnline(status)`; `fleetAdapter.ts` re-exports them so
   Fleet callers stay unchanged.
2. Route every reader above through it. Switched off reads with the existing "Switched off" copy
   (`settings.machines.status.switchedOff`, `fleet.status.switchedOff`; bot home reuses its goat_off kind), a grey dot,
   not online, not counted online, not selectable for a new thread, not openable for routing.
3. New Thread row `state` becomes `FleetMachineState`; `machineStatusText` adds `switched_off`.

No wire or host change (same decision as #4781). Turning the machine back On restores the raw state path.

## Verification plan

- Red first: `newThreadMachines`/`NewThreadMachinePicker.test.tsx` (row unavailable, "Switched off", sorted last),
  `MachinesSettingsPage.test.tsx` (row reads Switched off), `fleet/machineState.test.ts`, count helpers.
- Playwright `e2e/machines-switched-off.spec.ts`: Settings > Machines row and New Thread picker with an Off machine,
  before/after captures.
- `vitest run --project unit --project unit-compiled` (apps/web), `pnpm --filter ./apps/web typecheck`,
  `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD`.


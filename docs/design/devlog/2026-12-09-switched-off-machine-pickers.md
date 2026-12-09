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


## Plan audit (Terra xhigh, round 1): no P0/P1

Folded P2s:

- Bot home: reusing the goat_off kind would say "GOAT is off", which is false when only the link is switched Off here.
  It gets its own `switched_off` kind with the "Switched off" copy (`fleet.status.switchedOff`, already in every locale).
- `sidebarLiveHeads.ts` `sameLiveInputs` now compares `status.enabled`, so a change of the switch alone redraws.
- Home voters: Set as home stays on Pen presence (the home is chosen over Pen, not over this host's link); only the
  label reads "Switched off".

Left as is (P2/P3): a draft already pointed at a machine that is then switched Off keeps that machine (the same as one
that goes offline today); the host refuses the start and the error shows. Recent can list a switched-off machine
disabled above available ones, as it does for an offline one.

## Verification

- Red first: `MachinesSettingsPage.test.tsx` "reads a machine switched Off here as switched off" failed on base
  (`expected 'Laptop2 running' to be 'LaptopSwitched off'`); `newThreadMachines.test.ts` (Laptop listed available) and
  `botHomeRules.test.ts` (counted online) failed on base; all pass with the fix.
- Playwright `apps/web/e2e/machines-switched-off.spec.ts` failed on base with "LaptopOnline" in Settings > Machines and in
  the Run on picker; passes after, with `fleet-switched-off.spec.ts`. Captures are in the PR.
- `apps/web` vitest `--project unit --project unit-compiled`: 877/878 files passed; the one failure,
  `timelineEmbeds.test.tsx` (5 s timeout under load, untouched here), passed when rerun alone.
- `pnpm --filter ./apps/web typecheck`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check` (0 problems),
  `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings).
- `composer-machine-picker.spec.ts` fails on base and here at the same step (it clicks a sidebar "New thread" button
  that is now "New chat"); not touched in this slice.


## C-Gate review (Grok xai/grok-4.7 xhigh, per the owner's 2026-12-09 reviewer switch): no P0/P1

Folded: the Settings detail of a switched-off machine drew its stale sample and work under "Switched off"; it now
shows "—" like Fleet (Playwright asserts no load or memory; that assertion failed without the fix).

Left as is (P2/P3, follow up): sidebar live-head rows and the sidebar host count read raw state in
`packages/goat2-client` (`fleetLiveHeads.ts`, `fleetCounters.ts`; a switched-off machine there is usually `cached` and
already skipped); the bot dock names a switched-off machine "offline" with a Reconnect action; the settings scope badge
says "Offline" for it.


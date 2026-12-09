# Switched-off machines in @goat2/client and mobile; mobile About TestFlight link (#4790 follow-ups)

Base: `origin/goat2` @ `1499d85ff9` (includes #4790). Class C2 (client state + mobile UI, no wire change). Pure TS.

## Problem

#4790 made the web read a machine switched Off here (`status.enabled === false`, still sent as `state: "online"`
while Pen sees it) as switched off. Its C-Gate left these readers on the raw state:

- `packages/goat2-client/src/fleetLiveHeads.ts` `fleetLiveHeadRows`: lists a switched-off peer's live heads.
- `packages/goat2-client/src/fleetCounters.ts` `hostCountedRemoteMachines` (counts its host tally) and
  `orderFleetMachines` (`offline: false` for it).
- Mobile: `features/fleet/useFleetMachines.ts` `fleetSnapshotEnvironments` maps it to `connected`, so the Fleet
  switcher reads "Online" with an online dot and counts it online, and the bot computer rows say "Online via ...";
  `features/fleet/fleetLiveHeads.ts` `hasUsableHeads` lists its heads on Home.

Mobile About: the iOS beta link still points at the GOAT 1 TestFlight group (`join/4PXeSgXv`); GOAT 2's is
`join/zJ5YWq8h`.

## Plan

1. `@goat2/client` `fleetMachineState.ts`: `fleetMachineState(status)` (same contract as web's
   `apps/web/src/fleet/machineState.ts`) and `fleetMachineOnline(status)`, exported from the index.
   `fleetLiveHeadRows`, `hostCountedRemoteMachines` and `orderFleetMachines` read through it.
2. Mobile: `FleetMachineStatus` gains `switched_off` (connection state `switched_off` from the fleet snapshot);
   it reads "Switched off" (new catalog string in all 9 locales, words from web's `fleet.status.switchedOff`), a
   muted dot, counts offline, sorts with offline. Bot computer rows get a `switched_off` state ("Switched off", not
   reachable). `hasUsableHeads` uses `fleetMachineOnline`.
3. About: the iOS URL becomes `https://testflight.apple.com/join/zJ5YWq8h`; the test pins it and refuses the old one.

Out of scope here (strict non-overlap: no `apps/web`, no Rust): the web bot dock "Offline/Reconnect" and the Settings
scope badge "Offline" for a switched-off machine live in `apps/web/src/bot-home/BotModelDock.tsx` and
`apps/web/src/settings/settingsScope.tsx`. The fleet summary wire (`FleetMachineSummary`, which mobile reads first)
carries no `enabled` (nor `hidden`), so on a host with the summary feed the phone cannot see the switch until the
host adds it (`crates/goat2-host-ws/src/ws/feeds_fleet.rs` `project_fleet_summary`); the whole-fleet feed path
works now.

## Verification plan

- Red first: `fleetLiveHeads.test.ts`, `fleetCounters.test.ts`, a `fleetMachineState` test; mobile
  `useFleetMachines`/`fleetModel`/`mobileBotComputerRows`/`fleetLiveHeads` tests; About test.
- `pnpm --filter @goat2/client test` and typecheck, mobile vitest (touched files and i18n catalogs) and typecheck,
  `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD`.
- NOT RUN by rule: simulator boot (macmini: no Xcode builds, owner directive 2026-12-09).


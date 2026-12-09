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

## Done line (narrowed after the A-Gate)

The phone reads a machine as switched off when its fleet snapshot carries `status.enabled === false`: the whole-fleet
feed (`subscribe_fleet`, the fallback) and any injected snapshot. Current hosts answer `subscribe_fleet_summary` first,
and `FleetMachineSummary` has no `enabled` (`crates/goat2-contracts/src/machine.rs`, not copied by
`crates/goat2-host-ws/src/ws/feeds_fleet.rs` `project_fleet_summary`), so on those hosts the phone still sees
`state: "online"` until a host slice adds the field and `fleetMachineOfSummary` copies it. The mobile code here is ready
for that. Follow-up (Rust + contracts lane): add `enabled` (and `hidden`) to `FleetMachineSummary`.

## Plan audit (Grok xai/grok-4.7 xhigh, round 1): no P0; P1s folded

- `sameFleetMembers` (`packages/goat2-client/src/fleet.ts`) compared raw `state`, so an Off flip alone never
  republished the phone's fleet (`fleetInterest.ts`): it now compares `fleetMachineState` (red test in `fleet.test.ts`).
- Summary feed has no `enabled`: done line narrowed above.
- Stale counts: a switched-off machine keeps no host counts on the phone, its counter entry is `offline`, and
  `applyHotShellSummariesToNonLiveMachines` no longer fills cached counts back on it (red test).
- Folded P2s: the bot row ternary maps `switched_off` explicitly; `mapConnectionStateToFleetStatus` checks
  `switched_off` before the transport's sleeping return. `switched_off` is offline (health filter), never online.
- GOAT 1 (`origin/dev` `apps/web/src/components/settings/ConnectionsSettings.logic.ts:128-129`) reads a switched-off
  entry as Off before its live phase; v1 has no presence bit and no summary that strips `enabled`.

## Verification

- Red first on base, green after: `fleetMachineState.test.ts` (new), `fleetLiveHeads.test.ts`, `fleetCounters.test.ts`
  (`orderFleetMachines` offline, `hostCountedRemoteMachines`), `fleet.test.ts` (`sameFleetMembers`); mobile
  `useFleetMachines.test.ts` (switched-off row and hot-shell), `FleetSwitcherSheet.test.tsx`, `mobileBotComputerRows.test.ts`,
  `SettingsAboutRouteScreen.test.tsx` (iOS URL is `join/zJ5YWq8h`, never `join/4PXeSgXv`). The mobile
  `fleetLiveHeads.test.ts` case passes through the shared client fix.
- `@goat2/client`: vitest 76 files / 604 tests, `tsc -p tsconfig.json` clean.
- `apps/mobile`: full `pnpm run test` (unit + react) 842 files / 8085 passed, 1 skipped (before the hot-shell fold);
  after it fleet, goat-bot, About and i18n 137 files / 1218 passed; `tsc --noEmit` clean.
- `pnpm check:ratchets` pass, `python3 scripts/v1-lift.py --check` 0 problems,
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- NOT RUN: GOAT Dev iPhone simulator boot and screenshot (owner directive 2026-12-09 for this lane: no Xcode builds on the
  macmini; PR labelled `ui-screenshot-waived` on the owner's instruction). NOT RUN: cargo (pure TS, no Rust touched).

## C-Gate review (Grok xai/grok-4.7 xhigh, round 1): no P0/P1

The reviewer reran the client (76 files / 604), mobile fleet + goat-bot (132 / 1191) and About + catalogs (2 / 17) tests,
and confirmed each new test fails on the old predicates. Folded:

- P2: dropping host counts let `buildFleetMachineSummaries` fall back to loaded inbox and thread counts, so a
  switched-off machine with a local needs-you ref still sorted as Needs you. Its loaded counts are now 0 (red test).
- P3: a transport in `offlineEnvironmentIds` no longer turns a switched-off machine into "Offline".

Left (P3): a fleet member of a hub that is not connected reads "Checking…" before "Switched off" (the hub's list proves
nothing until it reconnects, the existing rule). GOAT 1's "Off" short label stays the web's "Switched off" wording here.

After the folds: full mobile `pnpm run test` 842 files / 8087 passed, 1 skipped; `tsc --noEmit` clean.




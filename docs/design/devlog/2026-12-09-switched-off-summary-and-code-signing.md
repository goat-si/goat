# Switched-off machines in the fleet summary feed; public code signing policy

Date: 2026-12-09. Base: `origin/goat2` 993007e7fe (includes #4790, #4800, #4802). Branch: `goat2_switched-off-summary-signing`.

## Problem

#4790 and #4800 made a machine switched Off here (`MachineStatus.enabled == false`) read as switched off in the web and
on the phone, but only from the full fleet feed. The compact summary feed (`HostFrame::FleetSummary` /
`FleetDelta`, `FleetMachineSummary`) has no `enabled`, so `fleetMachineOfSummary` (`packages/goat2-client/src/fleet.ts`)
builds a status without it: until the full fleet sync arrives, a switched-off machine that Pen still sees reads as
online on mobile and in the web's summary-fed views. Two web spots still render the switched-off state as offline:
the bot model dock (`apps/web/src/bot-home/BotModelDock.tsx`, "<machine> offline" plus Reconnect machine) and the
Settings scope badge (`apps/web/src/settings/settingsScope.tsx`, "Offline").

Separately, SignPath Foundation requires a public code signing policy on the project page before it signs releases
(#4802 added the opt-in workflow; runbook `docs/operations/windows-signpath.md`).

## Plan

1. Contract: `FleetMachineSummary.enabled: Option<bool>` (omitted when absent, `present_nonnull`, TS optional), same
   shape as `MachineStatus.enabled`. `project_fleet_summary` copies `m.status.enabled`; `summary_eq_for_delta`
   compares it, so switching a machine Off or On sends a `fleet_delta`. Regenerate `packages/contracts-rs`
   (TS type, schema, fixtures) with the contracts codegen.
2. Client: `fleetMachineOfSummary` copies `enabled` into `status`; `fleetMachineState`/`fleetMachineOnline` then
   read switched off from the first summary frame. Mobile consumes this mapping through `@goat2/client`.
3. Web dock: when the bot's pinned machine is switched off, the dock keeps holding the draft but says
   "<machine> is switched off" with a detail pointing at Settings > Machines, and offers no Reconnect machine
   (opening the machine cannot reach a machine switched Off here). `data-switched-off` marks it for tests.
4. Web scope: the Settings scope badge (selected environment and menu rows) says "Switched off" for a switched-off
   machine instead of "Offline". New catalog keys in all 9 web locales.
5. Docs: `docs/security/code-signing.md` and a short "Code signing policy" section in `README.md`: SignPath
   attribution, team roles, what is signed (only first-party binaries built from this repository by GitHub Actions),
   manual approval per release, privacy link, PowerShell `Get-AuthenticodeSignature` verification.

Out of scope: `pen/`, `pen_supervisor.rs`, `phones.rs`, `apps/web/src/planned/`, `apps/web/src/onboarding/`,
pull request seams, `ThreadHeaderBreadcrumb.tsx`; other web surfaces already read `fleetMachineState`.

## Proof plan

Red first: Rust contract roundtrip and `project_fleet_summary`/delta tests for `enabled`; `@goat2/client`
`fleetMachineOfSummary` test; web `BotModelDock` and `settingsScope` tests. Then `cargo test` on goat2-contracts and
goat2-host-ws, clippy `-D warnings`, `cargo fmt --check`, `@goat2/client` and `@goat2/web` typecheck and vitest,
`pnpm check:ratchets`, `v1-lift --check`, `check-discipline`. A-Gate and C-Gate: Grok 4.7 xhigh.


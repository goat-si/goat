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

## A-Gate (Grok 4.7 xhigh)

- P1 signing page overclaimed (fused desktop exe, approvals, "release fails"): fixed. The page lists the five
  first-party exes, the fused desktop exe and the NSIS setup, says `Uninstall.exe` stays unsigned, one approval per
  request (up to six per release), test certificate never signs a published release, and a failed or unapproved
  request ships that file unsigned.
- P1 `hidden` dropped on the summary feed the phone keeps: fixed. `FleetMachineSummary.hidden` with the same shape as
  `enabled`, copied in `project_fleet_summary` and `fleetMachineOfSummary`, compared in `summary_eq_for_delta` and
  `sameFleetMembers`.
- Declined: moving the dock copy into a `modelDockPlan` variant. The dock shows web catalog copy in all 9 locales and no
  action for a switched-off machine (`machine_offline` has no secondary; the primary is dropped), so nothing calls
  `openMachine`; the shared en/ko policy copy stays unchanged for mobile.

## Proof (head of the implementation commit)

- Red first: the contract and host-ws tests failed to compile without `enabled`/`hidden`; the client test failed on
  the missing `enabled`; the dock test failed (no `data-switched-off`); the scope test failed with `Offline`.
- `cargo test -p goat2-contracts`: all pass. `cargo test -p goat2-host-ws`: 270 passed.
- `cargo clippy -p goat2-contracts -p goat2-host-ws --all-targets -- -D warnings`: clean. `cargo fmt --all --check`: clean.
- Codegen: `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`, then the generated test passes.
- `@goat2/client` vitest: 606+ passed; `@goat2/client`, `@goat2/contracts-rs`, `@goat2/web` typecheck: pass.
- `@goat2/web` vitest (settings, bot-home, fleet, i18n, botModelPolicy): 972 passed, 124 unit files.
- `apps/mobile` vp test (unit + react): 1192 passed.
- `pnpm check:ratchets`: pass, 0 FAIL. `scripts/v1-lift.py --check`: 0 problems. `check-discipline` from the merge base: 0 findings.
- NOT RUN: the 3 web vitest browser-project files (Playwright Chromium is not installed on this Linux VM).
- NOT RUN: UI screenshots (text-only change in two existing spots; PR asks for `ui-screenshot-waived`).
- NOT RUN: mobile simulator (no production change under `apps/mobile/`; it reads the new field through `@goat2/client`).

## C-Gate (Grok 4.7 xhigh): no P0/P1

- P2 fixed: switched off wins over an open in flight in the dock (`BotModelDock.tsx`), so it never shows Check again
  (which calls `openMachine`) for a switched-off pin.
- P2 fixed: the page and README say the desktop exe is Electron's prebuilt launcher with GOAT 2's app written in, signed
  only if SignPath Foundation allows it, otherwise shipped unsigned inside the signed installer.
- P3 fixed: README says release signing requests need approval; the page names the verify step that fails a Windows
  build; Russian dock title matches the badge's gender. P3 kept: `sameFleetMembers` does not republish `enabled`
  undefined vs true, which reads the same state.
- After the fixes: `@goat2/web` typecheck pass; web vitest (bot-home, settings scope, i18n) 355 passed;
  `pnpm check:ratchets` and `check-discipline` rerun below.


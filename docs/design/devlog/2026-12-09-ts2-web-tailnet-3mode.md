# TS-2: direct connections in three modes and the tailnet peer action matrix (web)

Lane: part8 TS-2 (Tailscale and Pen 2 coexistence, stage 2, web and desktop UI). Branch
`goat2_part8_ts2_web_tailnet_3mode_ux` from `origin/goat2` `158998a86c` (#4702 TS-1, after #4683). Design:
[pen-lan-off.md](../pen-lan-off.md), section "Tailscale and Pen 2 coexistence"; host side in
[2026-12-09-ts1-pen-tailnet-3mode.md](./2026-12-09-ts1-pen-tailnet-3mode.md).

## Problem

TS-1 gave the host three direct modes (`HostSettings.directMode`: off, tailnet, lan) and reports the person's mode in
`host_status.lanConnections.mode`, but Settings › Machines still showed the v1.12 on/off switch, so nobody could pick
tailnet. On the peer lists, the join list still rendered a computer whose GOAT does not answer as a row without any
action when its caller passed neither SSH nor rescan, and Add a machine offered "Connect over SSH" for a fleet member
that publishes no tailnet address (direct mode off), which would install GOAT there again.

## Decisions

- Settings › Machines › On this computer shows "Direct connections" as a three-option radio group (Off (relay only),
  Tailnet direct, LAN + Tailnet) saved with `update_settings({ directMode })`, when the host reports
  `lanConnections.mode`. Without it (a host before TS-1, or a TS-1 host before its first start decided the setting) the
  on/off switch stays and saves `lanConnections` as before. Windows (`relayOnly`) is fixed to Off.
- The row's notes follow `lan_switch.rs` `status()`: the relayless reason in tailnet and lan, "open while Add a machine is
  open" when a lease holds lan, Pen's listener address ("Listening on ...") or its failure.
- The choice shows at once and stays until the host reports it, so there is no flicker back while the status frame is
  on its way; a refused save puts the host's mode back and says why.
- Join list (`OnboardingJoinPeer`): an unreachable computer is listed only when a person can act on it (Add a machine
  over SSH, or scan again). Every `<li>` holds one button.
- Add a machine: a tailnet device whose host name matches a fleet member (case, punctuation and the MagicDNS suffix
  aside) shows "In your fleet · Online/Offline" and opens that machine (Settings › Machines detail, or Fleet's
  machine settings) instead of connecting over SSH. Host-side filtering by member address stays as is (`tailnet.rs`
  untouched); the name match covers members in mode off, which publish no address.
- The CodeJoinGate list only shows while this machine is alone in its fleet, so it has no linked peers.
- Remote machine details show a route badge from `status.path`/`directRoute`: Tailnet direct, LAN direct or Relay; a
  route the host only assumed (direct, no route named) gets none.
- The fake host takes `directMode` as goat2-host does (`execute_8_9_14.rs`: a bare `lanConnections` clears the mode, a
  mode sets `lanConnections` true only for lan) behind `serveLanConnections({ directModes, mode })`.

## Verification

Failing first: 11 new tests failed on the base (`DirectModeRow.test.tsx` 4 of 5, `OnboardingJoinPeer.rows.test.tsx` 3,
`AddMachineDialog.test.tsx` linked peer, `MachinesSettingsPage.test.tsx` route badge 3) and pass after.

- `pnpm exec vitest run src/settings/machines src/onboarding src/fleet src/settings/MachinesSettingsPage.test.tsx
  src/settings/pairPhoneLanOff.test.tsx` (apps/web): 31 files, 232 tests passed.
- `pnpm --filter @goat2/web typecheck`: ok. `pnpm check:i18n`: 9 languages, 0 missing keys, 0 problems.
- `python3 scripts/v1-lift.py --check`: 0 problems. `pnpm check:ratchets`: pass (web-v1-inward-imports 0/0,
  web-v1-lift-outward-imports 0/0). `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Screenshots: a temporary Vitest browser (Chromium) harness rendering `MachinesSettingsMain` on the fake host, removed
  after capture: before (host without a mode: switch), after (tailnet mode with its listener), route badge, Add a
  machine with a linked peer.
- NOT RUN: `cargo test` (no Rust changed; `tailnet.rs` untouched), the packaged desktop app against a live TS-1 host with
  Tailscale, full `pnpm -r typecheck`, Playwright e2e.

## Review

- r1 (codex `xai/grok-4.7`, read-only, on `47b73f122f`): no P0/P1. Fixed forward on the branch: P2 name match (link only
  when exactly one other member has the name; this computer left out; MagicDNS suffix stripped from the tailnet name only),
  P2 the "nothing listens" hint hidden while an Add a machine lease holds the listener, P3 a stale save answer ignored,
  P3 Windows options `aria-disabled` so the checked one stays in the tab order. 234 tests pass after.
- Open P3s: the route is named "Tailnet direct" in the header, "Direct mesh" in Details and "Direct · Tailscale" in the
  fleet table; `WelcomeMachines` and `CodeJoinGate` open Add a machine without the fleet (CodeJoinGate shows only while
  this machine is alone); the radio options have no visible focus ring (`all: unset`, as the other controls in the file).

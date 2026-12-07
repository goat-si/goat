# OS side effects: no OS-level surprises (lane R)

## Goal
Every rule of the kind "GOAT must never surprise the person at the OS level" is written down, checked against the code
and real machines, enforced where a pattern can hold it, and small violations are fixed. Rule set:
[docs/design/os-side-effects.md](../os-side-effects.md).

## Baseline & Audit Evidence
- Baseline `48779df28a` (`goat2`), branch `goat2_os_side_effects`; plan commit `c87d0fe4e3`.
- Four read-only terra (gpt-6.1-terra, xhigh) audits pinned to `c87d0fe4e3`, one per rule family (macOS TCC, folders,
  Keychain and devtools; listeners and Local Network; elevation, quarantine, launch and credentials; focus,
  notifications, sound, sleep, background items and clipboard). Reported; their findings were re-read at the cited lines
  before use. The macOS audit ended partial.
- Observed now: this Mac Studio, `lsof` shows `goat2-pen` on `*:47021` and `goat2-host` on UDP `*:5353`, the rest
  on `127.0.0.1`; application firewall off. Windows PC1 (read-only PowerShell through a GOAT task): `goat2-pen` on
  `[::]:47021`, Defender Firewall Block pairs for `goat2-pen.exe` (4) and `goat2-host.exe` (5).
- Aside research: the first sessions returned `402 Insufficient credits` (one stopped earlier on a prompt-injection
  flag); re-run through the OpenCodex provider (`opencodex/anthropic/claude-opus-5-5`), four read-only sessions
  completed and are kept outside the repository for the research corpus; their findings feed the research section of
  the rule set. Aside was not used on Windows (owner instruction).

## Decisions
- One ratchet, `os-side-effect-apis` (`scripts/lib/os-side-effects.ts`), over production Rust, TS/JS (not
  `apps/mobile`), desktop Swift helpers and Pen Go; each existing call site is justified in
  `scripts/lib/os-side-effect-allowlist.ts`, and known violations are `OPEN` entries pointing at backlog items.
- Fixed here: bot banners are silent (they played the OS default sound against the sound setting); the main window
  stops a redirect away from the app instead of opening the default browser.
- Not fixed here (owner decision or larger): Pen direct listener and both mDNS paths (P1 proposal), Cursor Keychain
  probe (P1), git shim / CLT dialog, forge-helper credential env, passkey focus, unknown-type opens (P2), `goat2-pen
  up` service install (P3).

## Verification
- `node --test scripts/lib/os-side-effects.test.ts`: 5 pass.
- `pnpm check:ratchets`: `os-side-effect-apis` 0 / 0, all ratchets pass.
- `apps/web` vitest `src/v1/seam/goat2/notifications.test.ts`: 43 pass; the changed bot assertion failed before the fix.
- `apps/desktop` `node --test src/window/rendererNavigation.test.ts`: 3 pass; the redirect test fails with the old
  behavior restored. `tsc --noEmit -p apps/desktop/tsconfig.json`: clean.
- NOT RUN: Linux desktop checks, clean-machine Gatekeeper/SmartScreen checks, fresh-user macOS TCC sweep, full
  `pnpm -r typecheck` (CI runs it).

## Pen connections on this network off by default (owner decision 2026-12-07)

Plan [pen-lan-off.md](../pen-lan-off.md), decision in DECISIONS.md 2026-12-07; terra plan review two rounds.

- Other machines, read only, 2026-12-07: a Mac mini (app firewall off) had `goat2-pen` on `*:47021` and
  `goat2-host` on UDP `*:5353`; two Linux VMs had `goat2-pen` on `*:47021` and both `goat2-host` and `goat2-pen`
  on UDP `0.0.0.0:5353` (no ufw on one); the Windows PC as above. Reachability was not tested.
- Slice 1, #4142 (`b91c2ecc8a`): Pen's `direct.set` switch, no default change. Review r2 P1 in the migration advice;
  the advice moved to slice 2.
- Slice 2a, #4155 (`1f4947bc3a`): Windows relay only, the advice with the relay latch fixed, host mDNS sweep removed,
  contracts and host switch behind `HOST_DRIVES_SWITCH = false`. Review r1 P1 (the gate-off host forced `lan` over an
  operator's value) fixed; r2 PASS.
- Slice 2b, #4172 (`31a37032e6`): switch live, Pen default off, mDNS only with the listener, Settings › Machines
  switch, Add a machine lease (`lan_lease`), code-join discovery of computers that do not answer yet, nine locales.
  Review r1: 3 P1 (fresh install listening, mDNS with the listener off, host_status dedup) fixed. Review r2: 1 P1 (all
  undecided nodes starting off broke the migration for existing relayless nodes) fixed by settling a fresh install
  off before its first Pen and migrating existing nodes as before; not re-reviewed (two-round cap, as slice 1).
- Fast Rust, Windows check and PR Fast Gate were waived for #4155 and #4172 by the coordinator rule: `goat2` was red
  on the private `agent-iphone` git dependency since `271364186cf`; each squash body names the run and the local checks.
- The owner's Windows rule (rule 3: relay only, no inbound listener, no mDNS, outbound direct dials allowed) landed in
  slice 2a (#4155) on Pen's side and is enforced by the host since 2b (#4172). Lines at `31a37032e6`:
  - no listener beyond loopback: `relayOnly` (`pen/internal/daemon/direct.go:51`) refuses every non-loopback
    address on Windows. It applies at startup (`direct.go:103`) and to `direct.set` `lan`, which answers `failed`
    (`direct.go:218`). A configured loopback address still listens (contract v1.12).
  - no mDNS: `startMDNSOnce` returns on Windows (`pen/internal/daemon/mdns.go:471`), and `startupMDNS` starts it only
    with a listener (`mdns.go:488`).
  - host side: `relay_only()` is `cfg!(windows)` (`crates/goat2-host-kit/src/lan_switch.rs:24`). The switch then wants
    the listener off (`lan_switch.rs:141`), takes no Add a machine lease (`lan_switch.rs:73`), and migration stores off
    at once (`crates/goat2-host/src/pen_lan.rs:79`). Settings shows "Windows uses your relay only" with the switch
    disabled.
  - outbound direct dials stay allowed: the dialer races direct candidates and relays through `pathrace`
    (`pen/internal/daemon/race.go:24`), which has no Windows check.
  - tests: `TestWindowsNeverListensBeyondLoopbackNorRunsMDNS` and
    `TestWindowsStillListensOnAConfiguredLoopbackAddress` (`pen/internal/daemon/mdns_test.go`, with `goos` set to
    windows), `windows_is_relay_only` (`lan_switch.rs`), and the Windows branch of `lan_lease_ws`.
  - NOT RUN: the probe on the Windows PC after a Nightly carries it.
- NOT RUN: live probes after a Nightly carries 2b (macOS `lsof` with the switch off and on, Linux `ss`, the Windows
  PC: no listener on `:47021`/`:47022`, no UDP 5353, no new firewall rule) and a real code join between two Macs with
  the lease taken.

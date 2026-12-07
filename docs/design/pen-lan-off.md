# Pen LAN connections off by default (plan)

Status: plan for terra review (lane R, branch `goat2_pen_lan_off`, 2026-12-07). Follows
[os-side-effects.md](os-side-effects.md) OS-LISTEN / OS-LOCALNET and the P1 backlog item "Pen direct listener and LAN
discovery raise firewall prompts".

## Decision (owner and coordinator, 2026-12-07)

1. Direct LAN connections are off until the person turns them on: Pen listens on loopback and its relays only.
2. One mDNS implementation: the host and Pen never both run it. Pen's stays (it advertises Pen's own direct listener);
   the host's sweep goes.
3. Windows is relay only: no LAN listener and no mDNS at all, so Windows Defender Firewall never prompts. Outbound direct
   dials to other machines' listeners stay allowed (an outbound connection raises no prompt).
4. Code join (a new machine joins with a six-digit code by dialing the existing machine's direct port over its tailnet or
   LAN address): it works when the existing machine has LAN connections on (A), and the existing machine also opens its
   listener while its person has the Add a machine dialog open (B; the firewall prompt then follows that click; never on
   Windows). A relay-based code join (C) is a backlog item.
5. Migration on the first start after the update:
   - a node in a mesh with 2+ members and at least one relay gets LAN off and keeps working through its relays (the
     zero-relay gate already keeps uplinks for multi-member meshes, `pen/internal/daemon/anonymous_reach_test.go:21-23`);
   - a node in a mesh with 2+ members and no relay (a code-joined fleet without an account) keeps LAN on, on macOS and
     Linux, and Settings > Machines says why: turning it off would disconnect the fleet until someone signs in;
   - Windows: off (rule 3); a relay-less Windows member still reaches peers whose LAN is on through outbound dials.

## Why

Every machine checked on 2026-12-07 had `goat2-pen` on `*:47021` and UDP `*:5353` held by both `goat2-host` and
`goat2-pen` (Linux) or by `goat2-host` (macOS); DESKTOP-7ITA50E held 4 dismissed-prompt Block rule pairs for
`goat2-pen.exe` and 5 for `goat2-host.exe`. Windows keys firewall rules by program path, so each update can prompt again.

## Slices (behind a switch: nothing changes for people until slice 2 lands)

### Slice 1: Pen (Go) learns the modes; defaults unchanged

- `pen/internal/cli/common.go:180` `directListen`: new values `off` (no listener) and `lan` (`:<DefaultDirectPort>`,
  private peers only, today's default). Unset stays `lan` in this slice; an explicit address is unchanged.
- Windows (`runtime.GOOS == "windows"`): any non-loopback direct address becomes no listener, with one log line; mDNS
  never starts. Loopback addresses stay allowed (tests, forward).
- `pen/internal/daemon/mdns.go:279` `startMDNS`: start only when the direct listener runs (mDNS advertises its address;
  without it there is nothing to advertise). Browsing for peers to dial outbound stays possible without advertising:
  keep it off on Windows, on elsewhere only with LAN on.
- Live toggle: a control op `direct.set {"lan": bool}` (`pen/internal/daemon/control.go:256`) opens or closes the
  listener and mDNS without a restart, and reports the state in `status` and the snapshot (`direct: off|lan|address`).
- Tests: `direct_default_test.go` (values, Windows rule with an injected GOOS), `mdns_test.go` (no transport opened when
  the listener is off), a daemon test for `direct.set` open/close/open, and the existing relay tests for a two-member
  mesh with the listener off.

### Slice 2: host, contracts, web, docs; the default flips

- Contracts: `HostSettings.lan_connections: Option<bool>` (`crates/goat2-contracts/src/settings.rs`; absent = not
  migrated yet) and its patch field (`subscribe.rs`), plus `host_status.lanConnections { enabled, reason }` where reason
  is `relayless_fleet` when migration kept it on.
- Host: the Pen supervisor passes `GOAT2_PEN_DIRECT=off|lan` (channel-correct name, `pen/internal/state/names.go:80`)
  from the setting at spawn (`crates/goat2-host/src/pen_supervisor.rs:362`) and sends `direct.set` when the setting
  changes or the Add a machine dialog opens and closes (B), so no restart is needed. Windows always `off`.
- Migration: on the first host start with `lan_connections` absent and a Pen snapshot available, set it from rule 5 and
  persist; never again after that.
- Host mDNS removal: drop `spawn_lan_discovery` and its loop (`crates/goat2-host/src/pen_service.rs:258-490`, call at
  `:607`) and the now-unused `UdpMdnsTransport` / sweep code in `crates/goat2-mesh/src/pen/discovery.rs` (keep what other
  code still uses; zero built-but-unwired code). Its only effect today is a `pen_links` refresh hook; Pen's snapshot
  watch already refreshes links when peers change (to be confirmed in slice 2 with a test).
- Web: Settings > Machines gets a "Connections on this network" switch with one line of explanation, the migration
  reason when `relayless_fleet`, and on Windows a fixed "Relay only on Windows" line. The Add a machine dialog tells the
  host it is open (B). The new machine's code-join screen says, when the existing machine cannot be reached, that its
  person should open Add a machine or turn on Connections on this network. Copy goes through i18n.
- Docs: `docs/DECISIONS.md` entry (rules 1-5), `os-side-effects.md` OS-LISTEN / OS-LOCALNET rows to FIXED, allowlist
  entries for `pen/internal/daemon/direct.go`, `pen/internal/mdns/*` and `crates/goat2-mesh/src/pen/discovery.rs`
  updated, the P1 backlog item removed, backlog entry for relay-based code join (C).
- Also in slice 2: the review-r2 P2 on the ratchet (Go raw strings: backslashes are not escapes inside backquotes) with a
  test, and the research section of `os-side-effects.md` (Aside, 2026-12-07).

## Verification

- Slice 1: `go test ./pen/...` for the touched packages; Windows rule by injected GOOS; one real Windows run of
  `goat2-pen up --foreground` with `GOAT2_PEN_DIRECT` unset on DESKTOP-7ITA50E showing no `:47021` listener and no new
  firewall rule (read-only probe through a GOAT task).
- Slice 2: `cargo test -p goat2-host -p goat2-contracts -p goat2-mesh` for the supervisor env, migration (three cases)
  and `direct.set` calls with a fake Pen; web tests for the switch, reason line and Windows line; `pnpm -r typecheck`,
  `pnpm check:ratchets`. On this Mac after a Dev install: `lsof` shows no `*:47021` and no `goat2-host` UDP `*:5353`
  with the switch off, and `*:47021` with it on.
- Full terra review for both slices (Pen/mesh is risky code), at most two rounds.

## Open questions for review

- Does anything besides the `pen_links` hook read the host's LAN discovery (`LanPeerDiscovery::peers`)?
- Is `direct.set` safe while sessions are live on the direct listener (close drains or cuts them)?
- Should Pen browse mDNS (outbound only) with LAN off on macOS/Linux? This plan says no: discovery traffic is itself a
  Local Network prompt trigger on macOS 15+.

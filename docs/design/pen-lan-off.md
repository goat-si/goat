# Pen LAN connections off by default (plan)

Status: plan, revised after terra plan review r1 (lane R, branch `goat2_pen_lan_off`, 2026-12-07). Follows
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
   Windows). A relay-based code join (C) is a backlog item. A Windows machine cannot receive a code join under rule 3;
   the new machine's screen says so and points to signing in on both machines.
5. Migration on the first start after the update (approved rule; review r1 made "relay" and "fleet" precise):
   - a node with a usable relay gets LAN off and keeps working through it (the zero-relay gate keeps uplinks for
     multi-member meshes and for nodes with paired phones or live invites, `pen/internal/daemon/reach.go:8-32`);
   - a node without a usable relay that something reaches directly (2+ members, a paired phone, or a live pairing
     invite) keeps LAN on, on macOS and Linux, and Settings > Machines says why: turning it off would disconnect those
     machines or phones until someone signs in;
   - a node alone with nothing paired gets LAN off;
   - Windows: off (rule 3). A relay-less Windows member still reaches peers whose LAN is on through outbound dials; a
     relay-less Windows host with a phone paired directly loses that phone until it signs in (accepted with rule 3,
     stated in the DECISIONS.md entry).
   "Usable relay" means a relay whose uplink is `up` in a fresh snapshot (`crates/goat2-mesh/src/pen/snapshot.rs:35-49`,
   `:124-132`), not merely configured: an account held for deletion keeps relays configured but not usable
   (`pen/internal/daemon/account.go:909-916`), and a snapshot without the relay list (older Pen) counts as unknown, so
   nothing changes.

## Why

Every machine checked on 2026-12-07 had `goat2-pen` on `*:47021` and UDP `*:5353` held by both `goat2-host` and
`goat2-pen` (Linux) or by `goat2-host` (macOS); DESKTOP-7ITA50E held 4 dismissed-prompt Block rule pairs for
`goat2-pen.exe` and 5 for `goat2-host.exe`. Windows keys firewall rules by program path, so each update can prompt again.

## Slices (behind a switch: nothing changes for people until slice 2 lands)

### Slice 1: Pen (Go) learns the modes; no behavior changes

- `pen/internal/cli/common.go:180` `directListen`: new values `off` (no listener) and `lan` (`:<DefaultDirectPort>`,
  private peers only, today's default). Unset stays `lan` in this slice; an explicit address is unchanged.
- Windows enforcement waits for slice 2 (review r1 P1): in slice 1 Windows behaves as today unless the host asks for
  `off`. The Windows rule (any non-loopback address means no listener, no mDNS) is added in slice 2 together with the
  host change, so no Windows machine loses direct clients before the setting and migration exist.
- `pen/internal/daemon/mdns.go:279` `startMDNS`: start only when the direct listener runs (mDNS advertises its address;
  without it there is nothing to advertise). Browsing for peers to dial outbound stays possible without advertising:
  keep it off on Windows, on elsewhere only with LAN on.
- Live toggle: a control op `direct.set {"lan": bool}` (`pen/internal/daemon/control.go:256`) opens or closes the
  listener and mDNS without a restart. One goroutine owns the listener lifecycle, so toggles are serialized and an old
  `Serve` returning cannot clear a newer listener's state (`pen/internal/daemon/direct.go:41-60`). Every change runs
  `checkAddrs` at once, so signed address records are withdrawn or republished immediately instead of on the periodic
  pass (`pen/internal/daemon/addrs.go:136-139`, `:191-215`). A bind failure is reported in `status` and the snapshot
  (`direct: off|lan|failed|address`) with the error text.
- Closing the listener disconnects live direct sessions: it cancels the context the upgraded sockets run under
  (`pen/internal/relay/direct.go:328-350`), and those peers reconnect over relay through the normal reconnect path.
  Draining was considered and dropped: a session can live for days, so a drain would keep the port open.
- Tests: `direct_default_test.go` (values), `mdns_test.go` (no transport opened when the listener is off), daemon tests
  for `direct.set` open/close/open (addresses withdrawn and republished in the next snapshot, a live direct session
  closed and resumed over relay, a bind failure reported, rapid toggles converging to the last request), and the
  existing relay tests for a two-member mesh with the listener off.

### Slice 2: host, contracts, web, docs; the default flips

- Contracts: `HostSettings.lan_connections: Option<bool>` (`crates/goat2-contracts/src/settings.rs`; absent = not
  migrated yet) and its patch field (`subscribe.rs`), plus `host_status.lanConnections { enabled, reason }` where reason
  is `relayless_fleet` when migration kept it on.
- Host: the Pen supervisor passes `GOAT2_PEN_DIRECT=off|lan` (channel-correct name, `pen/internal/state/names.go:80`)
  from the setting at spawn (`crates/goat2-host/src/pen_supervisor.rs:362`) and sends `direct.set` when the setting
  changes or the Add a machine dialog opens and closes (B), so no restart is needed. Windows always `off`.
- Migration: while `lan_connections` is absent the supervisor starts Pen as today (`lan`), waits for the first fresh
  snapshot from that run, decides from rule 5, persists the setting and applies it with `direct.set`. It never decides
  from a stale or missing snapshot, and a snapshot without relay data leaves the setting absent (decided on a later
  start). Windows decides `off` at once (rule 3) and starts Pen with `off`.
- Temporary opening for Add a machine (rule 4 B): a lease, not the setting. The dialog takes a lease when it opens and
  renews it every minute while open; the host keeps the listener on while any lease is live (overlapping dialogs and
  windows count once each) and for 10 minutes at most without renewal, so a crashed window cannot leave it open. When
  the last lease ends the host applies the persisted setting again. Windows: no lease (rule 3).
- Host mDNS removal: drop `spawn_lan_discovery` and its loop (`crates/goat2-host/src/pen_service.rs:258-490`, call at
  `:607`) and the now-unused `UdpMdnsTransport` / sweep code in `crates/goat2-mesh/src/pen/discovery.rs` (keep what other
  code still uses; zero built-but-unwired code). Its only effect today is a `pen_links` refresh hook; Pen's snapshot
  watch already syncs links (`crates/goat2-host/src/pen_service.rs:895-900`); review r1 found `LanPeerDiscovery::peers` /
  `subscribe` read only by tests. Slice 2 adds tests that an address-only change and a reconnect in the snapshot still
  update links with the host sweep gone.
- Web: Settings > Machines gets a "Connections on this network" switch with one line of explanation, the migration
  reason when migration kept it on, and on Windows a fixed "Relay only on Windows" line. The Add a machine dialog takes
  and renews the lease (B).
- Code-join discovery (review r1 P1): today the new machine lists only tailnet peers that answer the direct health probe
  (`crates/goat2-host-core/src/tailnet.rs:41-56`, `:165-180`; `apps/web/src/onboarding/CodeJoinGate.tsx:80-95`), so with
  listeners off the screen would never appear. `tailnet_peers_list` also returns tailnet peers that did not answer
  (marked `goat: unknown`), and the gate shows them under "Not reachable yet" with one line: open Add a machine on that
  computer (macOS or Linux), then Refresh; Refresh probes again. Windows peers (Tailscale reports the OS) show "Windows
  machines can't be joined by code; sign in on both machines instead". Tests: gate with answering, unknown and Windows
  peers; host probe returning unknown peers; one real join on this Mac and macbookair with the lease taken.
  Copy goes through i18n.
- Docs: `docs/DECISIONS.md` entry (rules 1-5), `os-side-effects.md` OS-LISTEN / OS-LOCALNET rows to FIXED, allowlist
  entries for `pen/internal/daemon/direct.go`, `pen/internal/mdns/*` and `crates/goat2-mesh/src/pen/discovery.rs`
  updated, the P1 backlog item removed, backlog entry for relay-based code join (C).
- Also in slice 2: the research section of `os-side-effects.md` (Aside, 2026-12-07). (The review-r2 ratchet P2 on Go raw
  strings landed with #4134.)

## Verification

- Slice 1: `go test ./pen/...` for the touched packages; Windows rule by injected GOOS; one real Windows run of
  `goat2-pen up --foreground` with `GOAT2_PEN_DIRECT` unset on DESKTOP-7ITA50E showing no `:47021` listener and no new
  firewall rule (read-only probe through a GOAT task).
- Slice 2: `cargo test -p goat2-host -p goat2-contracts -p goat2-mesh` for the supervisor env, migration (three cases)
  and `direct.set` calls with a fake Pen; web tests for the switch, reason line and Windows line; `pnpm -r typecheck`,
  `pnpm check:ratchets`. On this Mac after a Dev install: `lsof` shows no `*:47021` and no `goat2-host` UDP `*:5353`
  with the switch off, and `*:47021` with it on.
- Full terra review for both slices (Pen/mesh is risky code), at most two rounds.

## Answers to the r1 questions

- Readers of `LanPeerDiscovery`: tests only; production holds the task for its change hook (removed with it).
- Live sessions on close: disconnected (above); they continue over relay.
- mDNS browsing with LAN off: no. Discovery traffic is itself a Local Network trigger on macOS 15+. Outbound dials (and
  Windows) use the signed address records peers publish when their LAN is on; a LAN-only peer that nobody publishes is
  not found, which is the cost of rule 1.

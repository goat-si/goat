# Pen LAN connections off by default (plan)

Status (2027-01-02): every slice and stage below landed, and the switch is live. `pen/internal/` paths are the former Go
source, in the repository history at `655ed95c9da`; the code is now `crates/goat2-pen-node/src/discovery/`.

Status when slice 2b was written: slice 1 landed (#4142), slice 2a landed (#4155), slice 2b (switch live, Pen default off, Settings switch, Add a
machine lease, code-join discovery) on branch `goat2_pen_lan_s2b`. Plan reviewed by terra (two plan rounds), each slice
reviewed in code (two rounds each). Follows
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
   Pen decides the migration, not the host (plan review r2 P1s): Pen alone holds every input. Its zero-relay gate already
   knows whether something is meant to reach this node: 2+ members, a paired phone, a live join invite
   (`pen/internal/daemon/reach.go:8-32`), and the host's first snapshot carries none of the phone or invite state
   (`pen/internal/daemon/snapshot.go:10-18`; the host attaches its phone list only after that snapshot,
   `crates/goat2-host/src/pen_service.rs:570-582`). "Usable relay" means at least one relay uplink reached `up` during the
   decision window, not merely configured: uplinks start as `connecting` (`pen/internal/daemon/daemon.go:679-701`), and an
   account held for deletion keeps relays configured but down (`pen/internal/daemon/account.go:909-916`). The decision
   window is bounded: Pen decides `off` as soon as any uplink is `up`; it decides `lan` only after 3 minutes with no uplink
   `up` while something reaches the node directly, and keeps waiting (listener as today, nothing persisted) while the
   answer is unknown, so a transient `connecting` never becomes a permanent LAN-on. Phone and invite state reaches Pen
   when the host registers its `goat2` service (after its first snapshot), well inside the window. Pen reports the
   result as `lanAdvice: "off" | "lan"` in the snapshot and `status` once decided (absent while undecided) and keeps no
   state of its own; the host stores it once as the setting, so the decision is made exactly once per machine.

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
- mDNS in slice 1 (review r2 P2): unchanged for every existing configuration, including an explicit `off` address and a
  bind failure; the new tie between mDNS and the listener applies only when the host sends `direct.set`, which only
  slice 2's host does.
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
- The migration advice (rule 5, `lanAdvice`) moved to slice 2 (slice 1 review r2 P1: the relay latch must ignore late
  callbacks of removed slots and respect a deletion hold); slice 1 ships the switch only.
- Tests: `direct_default_test.go` (values), `mdns_test.go` (no transport opened after `direct.set off`), daemon tests
  for `direct.set` open/close/open (addresses withdrawn and republished in the next snapshot, a live direct session
  closed and resumed over relay, a bind failure reported, rapid toggles converging to the last request), and the
  existing relay tests for a two-member mesh with the listener off.

### Slice 2: host, contracts, web, docs; the default flips

Slice 2 lands in two pieces behind a switch (docs/lanes/PART1.md "Split features ship behind a switch"): **2a** (Pen's
Windows relay only, the advice, the host's setting, migration and reconcile code, the host mDNS removal,
docs) ships with the host switch off (`HOST_DRIVES_SWITCH = false`): the host passes Pen `GOAT2_PEN_DIRECT` as it inherited
it (unset keeps Pen's default listener, an operator's `off` or address stays; slice 2a review r1 P1), so nothing changes
for people on macOS and Linux; Windows becomes relay only, as decided. **2b** (Settings › Machines switch,
Add a machine lease, code-join discovery, the web tests) turns the switch on and flips Pen's own default (unset means
off), so a Pen started outside the host never changes before the person can turn the switch back on.

- Pen: the migration advice `lanAdvice` (rule 5) with the relay latch set only for a still-configured slot under
  `relaysMu` and cleared or ignored while a deletion hold is on, decided and published under one lock; tests for an
  up/down pulse, up then hold before the decision, an up under a hold that lifts, and a removed slot's late callback
  (slice 1 review r2, slice 2a review r1). Whether something reaches the node is read before `relaysMu` is taken.
- Pen (2a): the Windows rule (no non-loopback listener, no mDNS; a configured loopback address still listens, without
  mDNS). Pen (2b): the default flips (`GOAT2_PEN_DIRECT` unset means `off`).
- The addrs check that `direct.set` asks for runs on one worker with a pending flag held through `checkAddrs` (slice 1
  review r2 P2).

- Contracts: `HostSettings.lan_connections: Option<bool>` (`crates/goat2-contracts/src/settings.rs`; absent = not
  migrated yet) and its patch field (`subscribe.rs`), plus `host_status.lanConnections { enabled, reason, relayOnly,
  direct, directError }`. `reason` is `relayless` while the setting is on and Pen's advice for the current run is
  `lan` (no usable relay, something reaches the node directly). It is derived from that advice at each read, never
  stored, so it survives restarts and stays true when the person turns the switch on later (slice 2a review r1).
- Host (live with 2b): the Pen supervisor passes `GOAT2_PEN_DIRECT` (channel-correct name,
  `pen/internal/state/names.go:80`), read again at every spawn so a restarted child follows the current setting and
  leases: `off` when the switch wants it off, an inherited value while undecided (else `lan`), `lan` or an inherited
  custom address when on. It sends `direct.set` when the setting changes or the Add a machine dialog opens and closes
  (B), so no restart is needed. Windows always `off`.
- Migration: while `lan_connections` is absent the supervisor starts Pen as today and waits for Pen's migration decision
  in the snapshot (rule 5); it then stores the setting and applies it with `direct.set`. No decision yet means nothing
  changes. The snapshot parser keeps "field absent" (older Pen: no decision) apart from an empty value
  (`crates/goat2-mesh/src/pen/snapshot.rs:41-49`, `:124-132`; review r2 P2). Windows decides `off` at once (rule 3) and
  starts Pen with `off`.
- Migration tests (Pen daemon): a two-member fleet whose relay comes up after 30 s decides `off`; a genuinely relayless
  two-member fleet decides `lan` after the window; a relayless single node with a paired phone decides `lan`; with a
  live invite, `lan`; alone with nothing paired, `off`; a deletion hold counts as no usable relay; a restart before the
  decision starts the window again and persists nothing.
- Temporary opening for Add a machine (rule 4 B): a lease, not the setting. The dialog takes a lease when it opens and
  renews it every minute while open; the host keeps the listener on while any lease is live (overlapping dialogs and
  windows count once each) and for 10 minutes at most without renewal, so a crashed window cannot leave it open. When
  the last lease ends the host applies the persisted setting again. Windows: no lease (rule 3).
- Host mDNS removal: drop `spawn_lan_discovery` and its loop (`crates/goat2-host/src/pen_service.rs:258-490`, call at
  `:607`) and the now-unused `UdpMdnsTransport` / sweep code in `crates/goat2-mesh/src/pen/discovery.rs` (keep what other
  code still uses; zero built-but-unwired code). Its only effect was a `pen_links` refresh hook; Pen's snapshot
  watch already syncs links (`crates/goat2-host/src/pen_service.rs:895-900`); review r1 found `LanPeerDiscovery::peers` /
  `subscribe` read only by tests. Addresses are Pen's alone: the host's links name members by node id and Pen's dialer
  picks the route from signed `addrs` records and its own mDNS, so an address-only change never reaches the host and
  needs no host test (the snapshot carries no addresses, slice 2a review r1); a member or relay change still wakes the
  links through the snapshot watch.
- Web: Settings > Machines gets a "Connections on this network" switch with one line of explanation, the migration
  reason when migration kept it on, and on Windows a fixed "Relay only on Windows" line. The Add a machine dialog takes
  and renews the lease (B).
- Code-join discovery (review r1 P1): today the new machine lists only tailnet peers that answer the direct health probe
  (`crates/goat2-host-mesh/src/tailnet.rs:41-56`, `:165-180`; `apps/web/src/onboarding/CodeJoinGate.tsx:80-95`), so with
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

### Slice 2b as built

- Pen: `GOAT2_PEN_DIRECT` unset runs no listener. A Pen started outside GOAT's host (a service unit, a hand-run `up`)
  starts without it; the host's switch still opens it live with `direct.set`, and `GOAT2_PEN_DIRECT=lan` keeps it for a
  Pen without a host. Starting an account deletion clears the relay latch under `relaysMu` (slice 2a review r2), and
  once decided `lanAdvice` follows the node (a relay up now or within the window means `off`), so the reason Settings
  shows never outlives its cause (slice 2a review r2).
- Host: `HOST_DRIVES_SWITCH = true`. New UI-only command `lan_lease {leaseId, release}` (refused on Windows and by the
  phone router) answers `lanConnections`; `host_status.lanConnections` adds `setting` and `leased`, and host_status
  wakes on every switch change (lease, Pen's report, advice, an expired lease).
- `tailnet_peers_list` peers carry `os` (`macos` / `linux` / `windows` / `other`, from Tailscale's "OS").
- Reviews r1 and r2 of 2b: a fresh install (no Pen node in its folder when the host starts) has nothing to migrate, so
  the host stores the setting off before its first Pen starts and it never listens before the person turns it on; the
  stored value keeps a later restart from looking like a migration. An existing node stays undecided and starts as
  before (an inherited value, else `lan`) until Pen's advice decides, so a relayless fleet or a phone paired directly
  keeps working through the migration. mDNS runs only with the listener from startup on (a node started off is
  never sent `direct.set`, since nothing differs). host_status compares the LAN status with the rest, so a lease or
  listener change alone sends. The dialog sends lease calls one at a time, so an end never overtakes a pending take.
  Pen's relay window counts from when a relay stopped being usable. The code-join gate keeps its list while it rescans.
- Web: Settings › Machines › On this computer › "Connections on this network" (`OnThisMachineSection`): the switch shows the
  setting and saves it with `update_settings`; notes for the relayless reason, an open Add a machine lease, a failed
  listener and Windows relay only. The Add a machine dialog takes a lease when it opens, renews it every minute and ends
  it when it closes. The code-join gate lists answering GOAT machines as before plus macOS/Linux computers under "Not
  reachable yet" (open Add a machine there, then Scan again) and Windows ones with the sign-in hint; phones and unknown
  devices never bring it up. Copy in all nine locales.


## Tailscale and Pen 2 coexistence, stage TS-1: three direct modes

The v1.12 switch tied two different things to one boolean: the LAN listener on the wildcard address with mDNS, and
direct connections over the tailnet. With connections on this network off, Pen ran no listener at all, so it also
stopped listening on and publishing its Tailscale addresses: a phone's direct candidates were empty and every peer on
the same tailnet went through a relay. TS-1 splits the switch into three modes (Pen contract v1.16, feature
`direct.mode/1`):

| Mode | Listeners | LAN discovery | Published addresses |
|---|---|---|---|
| `off` | none (relay only) | none | none |
| `tailnet` | one per Tailscale address (`100.64.0.0/10` on a Tailscale interface, `fd7a:115c:a1e0::/48`), never the wildcard | none | those addresses |
| `lan` | the wildcard listener, private peers only (as before) | mDNS | Tailscale and configured addresses |

- Pen: `direct.set` takes `mode`; without it the v1.12 `lan` decides, and a request with neither means off. Tailnet mode
  never binds a container or VM bridge, a veth pair or another VPN's macOS `utun` whatever address it holds, and runs no
  mDNS, so neither `off` nor `tailnet` opens a wildcard socket or UDP 5353. Backend listeners (what the node accepts on)
  and advertised endpoints (what it signs and tells phones) are separate lists: only an address a listener serves is
  advertised. Tailnet mode follows a changed set of Tailscale addresses only after it has stayed unchanged for 15 s, so
  an interface flap never re-signs the `addrs` record; lan mode settles its advertised Tailscale addresses the same way, the record follows only the settled set (never a live read, so a check mid-flap signs nothing), and watcher-applied changes spend a budget of 4 plus one per 2 hours (withdrawing everything when Tailscale disappears is free), so a flap of any period signs at most about 12 records a day (TS-1 hardening). When the listeners come on from none, the node forgets which members
  a relay won its last race to (`pathrace.ForgetNodeRelayWinner`), so its next dials race direct first.
  `GOAT2_PEN_DIRECT=tailnet` starts in tailnet mode. Windows stays relay only (rule 3): tailnet answers `failed` there.
- Host and contracts: `HostSettings.directMode` (`off | tailnet | lan`, absent on older settings) beside `lanConnections`. The
  person's mode is `directMode`, else `lanConnections` (true is lan, false is off); both absent is still "migration not
  decided" (rule 5 unchanged). Setting a mode also sets `lanConnections` (true only for lan); an older UI's `lanConnections`
  write clears `directMode`. `update_settings` takes `directMode`; `host_status.lanConnections.mode` shows it. The host sends
  `{"op":"direct.set","mode":m,"lan":m==lan}`, so a Pen older than 1.16 goes relay only for tailnet, and compares
  Pen's reported `directMode` (when present) to decide whether to send again. An Add a machine lease still opens lan.
- Out of TS-1: the Settings UI for the three modes (TS-2), Windows `tailscale serve` (TS-3), mobile (TS-4).

## Verification

- Slice 1: `go test ./pen/...` for the touched packages (no Windows behavior change to check).
- Slice 2 on Windows: after the Dev/Nightly install on DESKTOP-7ITA50E, a read-only probe through a GOAT task shows no
  listener on `:47021` (release) or `:47022` (Dev), no `goat2-host` or `goat2-pen` UDP `5353`, and no new firewall rule.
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

## Stage TS-3: Windows tailnet behind `tailscale serve`, and code join through a relay (option C)

Windows stays relay only in the sense of rule 3: Pen never listens beyond loopback there. TS-3 adds two ways to reach a
Windows machine anyway, without a firewall prompt:

- **Tailnet mode on Windows** (Pen contract v1.17, feature `direct.serve/1`). Pen listens on `127.0.0.1:<direct port>`
  (the backend listener) and asks Tailscale to forward that TCP port on its Tailscale addresses to it
  (`tailscale serve --bg --tcp=<port> tcp://127.0.0.1:<port>`, started without a console window). Backend listeners and
  advertised endpoints stay separate: the `addrs` record and phone candidates carry the Tailscale addresses the route
  covers, never the loopback backend. Protect existing, reject new: Pen reads `tailscale serve status --json` first, adds
  its route only to a port where Tailscale serves nothing, uses exactly its own forward as it is, and leaves anything
  else on that port (another forward, HTTP or HTTPS, a web handler, a Funnel, a foreground serve, a Tailscale Service) untouched, closes the
  backend and reports `failed` with a `directError` that says so. The route Pen added is named in
  `tailscale-serve.json` before it is added and removed on a switch away from tailnet, at the end of the run, or at the
  next start (unless that start is in tailnet), each time only while Tailscale still holds exactly that route; a
  matching route the file does not name is the person's and is never removed. Every minute Pen reads the route again.
  Ownership is per route: the file lists port and target, and a route named for another port (the port changed) is
  removed or stays named on its own, never standing for the new port (review r1 P1). Reading and changing the serve
  config are separate CLI calls, so a handler added in that one-call window can still be replaced (accepted, review r1
  P2).
  The host now honors a `tailnet` setting on Windows (`desired`, `spawn_value`, `host_status.lanConnections.mode`).
- **Code join through a relay** (option C, feature `join.code.relay/1`). An Add a machine lease now also opens Pen's
  code join rendezvous on every platform (Windows included, where the lease opens nothing else): the host sends
  `join.code.relay` with its label when the first lease is taken, renews it every minute and closes it when the last
  lease ends (Pen also ends it 10 minutes after the last call). The label is the tailnet's MagicDNS suffix and the
  machine's Tailscale IPv4 (`tail1234.ts.net/100.101.1.2`); the new machine's host computes the same label for the peer
  it picked (also from its IPv6) and passes it with `join.code`. Pen tries the address first; when it does not answer
  it opens client sockets to the rendezvous's nodeId on its relays, reads the node's nodeId and Noise key from the first
  message, and runs the unchanged code join session there: the same six-digit code from the handshake hash, the same
  accept on the joined machine and confirm on the new one, the same checks. The rendezvous admits `join-code` sessions
  only, and every rendezvous socket counts as one source, so it holds at most one pre-hello place. The label is no secret; whoever takes the rendezvous can only show a code that does not match the other screen
  (the same exposure as `/v1/node` on the direct listener) or keep it busy. A relay that requires an entitlement refuses
  the rendezvous uplink of a machine without an account, so option C needs a relay both machines use without one (the
  build's allowlist relays today).
  A code join by MagicDNS name (TS-5/TS-6) meets the rendezvous too: the new machine's host takes the label from the
  peer its own `tailscale status` lists under that name (the peer's name and first Tailscale IPv4, which is the label
  the peer computes for itself) and never resolves the name; a name no listed peer carries, or a peer without an IPv4,
  gets no label and the join stays direct only (TS-3/TS-5 audit, 2026-12-09).
- **One source behind `tailscale serve`** (known limit, TS-3/TS-5 audit 2026-12-09). Tailscale's TCP forward reaches the
  loopback backend from 127.0.0.1, so on Windows every tailnet peer has the same address key: the direct listener's
  per-address handshake bucket (64, 16 per second), pending and connection caps, and the code join's one pre-hello place
  per source hold the whole tailnet together, the way the rendezvous counts as one source. The global caps are
  unchanged and nothing trusts a loopback source (`PrivatePeer` only gates the listener, which serves tailnet traffic
  here), so one tailnet device that keeps handshaking without an admitted key can make the others' direct sessions
  fail: a client session then goes on through its relays, but a code join that already opened the direct socket ends
  with an error when its handshake is refused or its pre-hello place is taken (it does not retry through the
  rendezvous), and the person starts it again. Splitting them needs Tailscale's PROXY protocol (`tailscale serve --proxy-protocol=2`, a
  `ProxyProtocol` field GOAT's route recognizer must then accept) with a fallback for older Tailscale clients; that is
  follow-up work and needs a Windows run with a real `tailscale serve`.

Not in TS-3: the Settings and Add a machine copy for these cases (TS-2), mobile (TS-4).

## LAN address hygiene and diagnostics (W4-6a, Pen contract v1.19)

Problem (2026-12-08): a machine with connections on this network on handed phones and LAN peers every private address
of every interface that was up. On Windows-hosted fleets and on Linux and macOS machines with Docker, WSL, Hyper-V,
VMware, VirtualBox or a VPN, that meant `vEthernet (WSL)`, `docker0`, `br-*`, `wg0`, a corporate `utun` and
APIPA (`169.254.*`) addresses in the pairing QR, the `addrs` answer and mDNS. A pairing QR takes at most 4 addresses
in the answer's order and the answer was sorted, so `10.*` and `172.*` bridge addresses pushed the real
`192.168.*` Wi-Fi address out, and phones stalled dialing addresses nothing routes to. A lan listener that nobody
could reach also looked healthy in status.

Rules (pen/internal/daemon/lanaddrs.go):

- **LAN addresses only.** Private IPv4 (RFC 1918) on an interface that is up and running (`FlagRunning`, so an
  unplugged NIC counts as dead), not loopback, not point-to-point, and not a container, hypervisor, VPN or tunnel
  adapter by name (the tailnet list `virtualIface` plus `utun`, `tun`, `tap`, `wg`, `ppp`, `zt`,
  `tailscale`, ... and Windows friendly names holding `vEthernet`, `Hyper-V`, `WSL`, `VMware`, `VirtualBox`,
  `VPN`, `Docker`, `Bluetooth`, `Loopback`, `Local Area Connection*`). Never link-local: no member dials it
  (`dialable`), and a phone candidate carries no zone. Tailscale addresses keep their own path (`tailnetBindIPs`).
- **Default route first.** The interface holding the default route (found by connecting a UDP socket toward
  `192.0.2.1`, which sends nothing) goes first, then `en*`/`eth*`/`wl*`/`Wi-Fi`/`Ethernet`, then any other
  name. The answer is the addrs record's addresses (sorted) followed by the LAN addresses in this order, so the QR's
  "other IPv4" slots get the real NIC.
- **Self-probe before handing out.** Each LAN address is probed with `GET /v1/node` on this node's own listener
  (1 s, cached 45 s) and must answer this node id. It catches an address that left the machine and another program
  bound to the same address and port; it cannot see an inbound firewall (traffic to one's own address never crosses
  it), which the text of `lan_unreachable` says to check.
- **Diagnosis in status and snapshots.** While a lan wildcard listener runs, a watcher diagnoses every 30 s:
  `lan_no_address` (naming up to four skipped adapters and why) or `lan_unreachable`. `direct` stays the
  listener's address; `directError` and the new `directErrorCode` carry the warning. Codes also mark the existing
  failures: `windows_relay_only` (now also at startup), `port_in_use`, `port_forbidden` (with the Windows
  excluded-port-range hint), `address_unavailable`, `listen_failed`, `no_tailnet`.

Unchanged: the default stays `off`; Windows stays relay only (rule 3); tailnet mode's binding rules. Not in this
slice: showing the lan warning in Settings › Machines (the host passes `directError` through
`host_status.lanConnections.directError`, and the web shows it only while `direct` is `failed`), and a WSL2 guest's
own `eth0` (a Pen run inside WSL2 sees a NAT address that only the Windows host reaches).

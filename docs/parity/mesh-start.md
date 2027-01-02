# Mesh startup: connections and round trips (R-G)

**Status 2027-01-02:** GOAT 2 rows, paths and runs below describe the commits they name. The Go Pen node and its `relaytest` fleet were removed in #7588 (2026-12-28), so the real-Pen runs cannot be repeated from this tree.

## Pins and counting boundary

- v1: `916b5ccc1b2b6d4ecd991ab1573172bab8fb1cc4`, export `/tmp/goat-v1-916b5cc` (the export has no Git metadata; its identity depends on its preparation).
- GOAT 2: `f3a674c4e2aed2daae3791aa56ccd28351e7a7af` (`origin/goat2`, fetched for this research); `goat2/` below names this tree.
- PRD: `8f8139d45942d6f10a3b5d9623701038a41fa4be`, `goat2-design/` below names that tree.

**Terminology:** Let M be total machines including self, P=M-1 other members, R configured relays. The request's N other machines means P=N; the PRD's 20 and 200 mean M=20 and M=200. Count directed requests separately from physical TCP sockets, WebSocket connections, and logical peer streams; a multiplexed stream is not an additional TCP socket. A round trip is a request and its corresponding response, not a count of one-way messages, elapsed latency, or a number inferred from opens. Report both total exchanges and critical-path sequential RTTs. Retries and multiple routes matter.

## OBSERVED: v1

1. Pen starts an uplink per configured relay and schedules periodic all-member sync; the default interval is ten minutes (`apps/pen/internal/daemon/daemon.go:34-35`, `apps/pen/internal/daemon/daemon.go:246-247`, `apps/pen/internal/daemon/daemon.go:389-410`, `apps/pen/internal/daemon/daemon.go:480-505`). A push skips self, concurrently opens a member session and runs mesh sync; it closes that session afterwards (`apps/pen/internal/daemon/push.go:29-64`, `apps/pen/internal/daemon/push.go:102-110`). Dashboard presence refresh may initiate that sync sooner (`apps/pen/internal/daemon/presence.go:3-27`). Do not charge every periodic push to host startup without observing its trigger.
2. Client startup acquires supervisors for persisted routes concurrently, subject to whether the entry is enabled and compatible (`packages/client-runtime/src/connection/registry.ts:301-311`, `packages/client-runtime/src/connection/registry.ts:413-427`). With several routes, checks are forked concurrently, but connection attempts follow their results in order, not necessarily all in parallel (`packages/client-runtime/src/connection/driver.ts:114-128`, `packages/client-runtime/src/connection/driver.ts:158-188`). A session subscribes to shell state and can use early snapshot/resume state (`packages/client-runtime/src/state/shell.ts:627-665`). Remote launcher family reads are retained by the sidebar (`apps/web/src/components/sidebar/RemoteLauncherReads.tsx:14-25`).
3. Hub discovery is conditional on capability and authorization; it subscribes to hub nodes, so hub paths introduce their own control traffic (`packages/client-runtime/src/connection/hubProxyDiscovery.ts:367-403`). Pen-generated SSH config uses `ProxyCommand` for member connections and `pen pipe` connects standard input/output to a member TCP port (`apps/pen/internal/cli/sshconfig.go:125-132`, `apps/pen/internal/cli/pipe.go:97-105`). SSH, hub proxy and direct paths are distinct configurations, not proof that every roster member always receives a dedicated SSH connection.

**INFERRED estimate, not a wire measurement:** The PRD table gives 38/398 startup trips and 19/199 live lines for 20/200 total machines (`goat2-design/prd-src/mesh.md:191-195`). Its adjacent startup inventory describes a connection and shell subscription per connected remote (`goat2-design/prd-src/mesh.md:33-45`). Assuming all M-1 peers are configured, reachable and connected, one logical connection establishment plus one shell subscription response per peer yields 2P = 38 or 398 conceptual request/response operations, and P = 19 or 199 peer lines per machine. Across M symmetric initiators the corresponding directed totals are 2M(M-1) = 760/79,600 and M(M-1) = 380/39,800 initiated peer connections, not necessarily distinct undirected pairs. Add R uplinks per machine, or MR for the fleet, separately; actual sockets depend on transport and multiplexing. The PRD does not provide a protocol-level derivation and code above does not prove exactly two network RTTs per peer: handshakes, snapshot fetches, checks, authentication, SSH/hub and retries can add exchanges. The table's ten-minute push numbers 380/39,800 match M(M-1) directed pushes, assuming every member pushes once; their timing, overlapping connections and responses are not measured (`apps/pen/internal/daemon/push.go:29-64`).

## GOAT 2 mapping

| Boundary | OBSERVED at the GOAT 2 pin | R1 comparison |
|---|---|---|
| Pen 2 | Daemon starts one uplink per configured relay, direct listener and address loop, and still schedules periodic all-peer pushes; presence still uses peer sync (`goat2/pen/internal/daemon/daemon.go:413-419`, `goat2/pen/internal/daemon/daemon.go:500-527`, `goat2/pen/internal/daemon/push.go:30-65`, `goat2/pen/internal/daemon/presence.go:3-25`). | One uplink per relay exists; it alone is not an account-room summary/hash/delta implementation. Phone code explicitly says room presence awaits R-B (`goat2/pen/mobile/mobile.go:1-6`). |
| Host / S14 | Host creates RemoteLinks and spawns the Pen service; the service watches the Pen snapshot, registers `goat2`, serves peer deliveries and syncs member links when the Pen binary is available (`goat2/crates/goat2-host/src/server.rs:1008-1019`, `goat2/crates/goat2-host/src/server.rs:1034-1045`, `goat2/crates/goat2-host/src/pen_service.rs:90-102`, `goat2/crates/goat2-host/src/pen_service.rs:120-160`). | Local watch/registration are not the relay summary subscription. If Pen is absent or unavailable this path cannot establish all peers; zero connections in that case is not R1 compliance. |
| S13/S16 | Each non-self snapshot member gets a task; unknown bindings first probe, then a bound member gets a card link. A link opens a Pen service stream, performs a WebSocket handshake, reads/checks `mesh_hello`, and sends `subscribe_cards` (`goat2/crates/goat2-host/src/pen_links.rs:520-553`, `goat2/crates/goat2-host/src/pen_links.rs:621-650`, `goat2/crates/goat2-host/src/pen_links.rs:436-480`, `goat2/crates/goat2-host/src/remote_links.rs:252-269`). | **Not R1:** in the all-reachable case it attempts P peer links and P per-peer card subscriptions; a first-use binding also incurs a probe. Exact physical socket count and RTTs require a transport trace. |
| Dial control | Shared gate has four slots with a five-second hold, and its current retry is v1-style half-to-full jitter up to five minutes (`goat2/crates/goat2-mesh/src/connect.rs:1-6`, `goat2/crates/goat2-mesh/src/connect.rs:15-38`, `goat2/crates/goat2-mesh/src/connect.rs:48-50`). | Four concurrent setup slots do not establish R5 idle closure or all R6 pacing/backoff conditions (`goat2-design/prd-src/mesh.md:184-185`). |
| Debug remotes | `GOAT2_MESH_REMOTES` is a debug-only JSON list of up to 256 ws:// remotes, each attached as a link; release builds ignore it (`goat2/crates/goat2-host/src/remote_links.rs:425-465`, `goat2/crates/goat2-host/src/server.rs:1010-1017`). | Useful for host scaling, but bypasses Pen and the relay; it cannot validate R1. |

R1 specifies one relay session per relay, a summary subscription carrying cached roster hash, a delta if changed, 2–3 round trips independent of member count, zero peer lines and zero per-machine thread subscriptions at startup (`goat2-design/prd-src/mesh.md:178-181`). The above is a source comparison, not a measured startup result; neither exact GOAT 2 RTTs nor all line counts can be concluded from it.

## Baseline harness

`scripts/mesh-start.sh 20 <new-output-directory>` (or `200`) starts a debug `goat2-host` in
an isolated data directory, with a fake Pen control socket and a fake `goat2-pen pipe` on its PATH.
The argument counts **other** members, so the total including the host is 21 or 201. The fake
peers supply an empty card set and a unique `mesh_hello`; the host performs its real first-use
binding probes and card links. The runner records stream opens and closes, subscriptions, dials,
completed probes, host readiness, maximum dial slots, and time until all peers report synced.
It samples at host ready and 10 and 60 seconds later. A probe is counted only after hello and
close without a subscription; open or failed streams are reported separately. The host-ready sample
is informational: host readiness can precede Pen linking, so it is not an R1 gate. The zero peer
line and subscription gates count cumulatively through the 60-second observation window; failures
are expected for the eager-linking baseline. Fixture failures and a missing all-synced milestone
fail the run separately when any dial occurred.
If there are no dials, all-synced is not applicable; the harness still requires the snapshot watch,
registration and client-list control operations, so a missing Pen session is not a zero-link pass.
Add `--enforce-zero` after the output directory to make either cumulative zero gate fail the command, for the
wanted-set implementation; the baseline mode records expected failures without failing the harness.
Event counts are cut off at the target timestamp; `/debug/mesh` is fetched just afterward, and the
result records its sampling delay. Time to all synced is observed by polling, not an exact transition time.
The six measured runs are in [RESULT.md](mesh-start-baseline/RESULT.md) and
[RESULT.json](mesh-start-baseline/RESULT.json).

The fake-Pen mode measures local IPC and logical service streams, not physical peer connections or
relay round trips. It does not validate the Pen transport, authentication, relay uplinks, or non-empty
card snapshots.
Follow-up: add a mixed online/offline member variant and observe whether PenLinks attempts dials
to members marked offline, including retries and resulting line counts.

## Real Pen and relaytest mode

`scripts/mesh-start.sh 20 <new-output-directory> --real-pen` (or `200`) runs the real host,
real Pen node and relaytest fleet. `--pen-only` leaves the host stopped and measures Pen's own
mesh-sync floor. This mode uses prebuilt `relaytest` and `goat2-pen` at
`~/.cache/goat2/scratch/goat2_parity/rg1b-build/` and the worktree's `target/debug/goat2-host`.

Both were Go binaries built from `pen/`. `relaytest` has no replacement in the tree, so the mode runs only with
binaries kept from before #7588; the shell runs disk preflight.
Every process uses a scratch HOME; the Pen state is the host data directory's `pen/`. Relaytest
maps each `#i` to a distinct listener and writes the node IDs in `members.txt`. Each listener
serves the same WebSocket and stable machine identity as the fake-Pen mode. Child readiness is
bounded and process groups are stopped and reaped on exit. The output directory must not exist.

Relay message observations are grouped by `(node, sid)`. For each nonzero SID, the counter keeps
`data` and `open` messages in relay event order and counts changes of direction, including the
client-to-node changes used as request/answer pairs. Consecutive messages in one direction form one
run; this is a wire-direction convention, not proof of semantic request/response pairing. Session
zero auth and control messages are kept separately. Every member's messages, session counts and
transitions are in the JSON. Counts include Pen's own mesh sync. The separately measured Pen-only
run is a floor; subtracting it from a host run is an estimate because the runs' timing and control
traffic differ. The host's first-use service probe and subsequent card link use the same member
but distinct sessions. Relaytest now records the SID on service and mesh events. The harness matches
each remote stream to a unique service lifetime for that member and reports ambiguous overlaps as
unattributed; it then counts messages and direction transitions for that SID.

The remote logs `mesh_hello`, `subscribe_cards` and `cards_caught_up` for each card link: the last
two form one observed application request/answer exchange without setup handshakes. It also records
the caught-up time from host start for each member. Exact end-to-end sequential exchanges including
TCP, WebSocket, Noise and auth handshakes are not determined by these observations: TCP handshakes
are not logged and overlapping service sessions cannot always be matched to a remote stream. Per-member
counts of all node messages from host start through caught-up are explicitly labelled upper bounds,
not round-trip counts. Times use the relay's start wall clock plus its monotonic offsets; remote
and host event times are wall-clock milliseconds, and debug snapshots are sampled after each target.
A first-use probe is counted only when a remote stream closed after hello without subscribing.
R1 zero-line and zero-subscription gates remain cumulative through +60 seconds, and the host-ready
sample is informational. The relay fixture uses local loopback, one relay, empty card snapshots and
N other members; it does not establish behavior on a WAN or with non-empty cards.

## Harness gaps and proposed scenarios

**OBSERVED:** R-A's 200-device relay test mode is a done criterion, not evidence that it was run (`goat2/docs/lanes/PART4.md:108-113`); R-G asks for 20/200 measurements (`goat2/docs/lanes/PART4.md:151-152`, `goat2-design/prd-src/mesh-design.md:220`). Pen has a relaytest fleet with uplink observation, message events and fake members; the real-Pen runs above exercise 20 and 200 members. This fixture does not implement the R1 account-room summary protocol. The existing mesh-30 real-host gate expects 30 fake remote subscriptions and uses host/remote metrics (`goat2/crates/goat2-parity/src/mesh30/real_gate.rs:354-367`, `goat2/crates/goat2-parity/src/mesh30/real_gate.rs:462-477`). Debug `/debug/mesh` exposes per-link dial history, connected state and gate counts, not relay RTT counts or physical sockets (`goat2/crates/goat2-host/src/remote_links.rs:468-486`, `goat2/crates/goat2-host/src/remote_links.rs:522-572`).

**PROPOSED:** use a controlled Pen 2 relay process with seeded fake authenticated members and an instrumented host plus Pen daemon; record each TCP accept/close, WS upgrade/close, relay session, peer stream, request/response correlation and subscription by type, node and relay. Count opened, concurrently live and peak lines at the ready milestone and at fixed 10, 60 and 300 seconds; distinguish local IPC, relay uplinks, direct peer sockets, relay client sockets, and logical streams. Exclude the observer's own traffic. Report retries, failure/timeout and missing instrumentation explicitly; do not silently count a timed-out request as a response. Instrument the actual exchange boundaries, not only `/debug/mesh`; pair client and server events to avoid counting both ends twice. Capture both fresh and persisted roster/bindings and a changed-roster restart. Measure all hosts as well as one observer, and record topology, route, relay count and membership convention.

- `mesh_start_20` / `mesh_start_200`: M=20/200 including observer, with one and two relays as separate configurations. Require R1's 2–3 sequential startup RTTs per the agreed counting boundary, one session per relay, one summary subscription with hash and conditional delta, zero startup peer lines and zero per-machine thread subscriptions; record aggregate exchanges too. Current eager S16 behavior is expected to fail the zero-peer gate when peers are reachable; this is an inference from the code above, not a run.
- `mesh_start_200_changed` and `mesh_start_200_unchanged`: assert hash, delta versus unchanged and no full roster on an unchanged cache; separately test missing/invalid cache and relay reconnect (`goat2-design/prd-src/mesh.md:180-181`).
- `mesh_start_interest_idle`: open selected machines then release interest; check R5 desktop >16 shrinks to 8, protected active/visible lines survive, 60-second grace and relay idle / five-minute LAN idle deadlines; record the 10-second sweep interval (`goat2-design/prd-src/mesh.md:184-185`). Define test time relative to each connection's last activity, not merely host start.
- `mesh_start_unreachable_multiroute`: inject offline peers, multiple relay paths and failed handshakes; check bounded setup and expose all retries without treating failures as success (`goat2/crates/goat2-mesh/src/connect.rs:48-50`, `goat2-design/prd-src/mesh.md:185-186`).

A comparable v1 count is feasible in principle with an instrumented relay and fake peers plus client/SSH/hub observers, but Pen relay counts alone miss direct paths and browser shell subscriptions. Existing code cited above is insufficient to certify a 20/200 end-to-end run or derive physical RTT counts.

## Open questions

1. Does “2–3 round trips” mean per relay session or end-to-end critical path across parallel relays, and does it include TCP/TLS/WS and authentication? Set this before making it a hard gate (`goat2-design/prd-src/mesh.md:178-180`).
2. Is the 16→8 limit a transient trigger with protected-line exceptions rather than an unconditional instantaneous hard maximum? The wording includes grace, sweep and exemptions (`goat2-design/prd-src/mesh.md:184-184`).
3. Where will the R-B room/hash/delta protocol live, and how will its instrumentation distinguish the summary from peer sessions? Relaytest supplies the many-member relay fixture; debug remotes still bypass Pen (`goat2/crates/goat2-host/src/remote_links.rs:425-465`).
4. Which v1 configuration should define the comparison: persisted environments, Pen-only roster, SSH hub, or all separately? These paths have distinct startup prerequisites (`packages/client-runtime/src/connection/registry.ts:413-427`, `packages/client-runtime/src/connection/hubProxyDiscovery.ts:367-385`).

NOT RUN: builds, tests, servers, model calls, live network measurements, and v1/GOAT 2 runtime startup. Source inspection only.

## Probe-then-redial delay

On lidge on 2026-12-01 at G1b `78c48763fb2`, two 200-member runs with a pre-seeded
binding cache and no probes synced in 32,028 and 31,430 ms. They opened 202 `goat2`
service streams each: two early subscriptions closed and 200 opened after the restart.
An additional info-logged seeded run synced in 31,509 ms with 200 service opens and no
probes; it too logged the first session ending at +83 ms and registration at +30,089 ms.
Two normal diagnostic runs synced in 31,634 and 31,479 ms, with 200 probes and 400 and 401 service
opens respectively; a normal control synced in 31,401 ms with 200 probes and 403 service opens. Results are from host start, not from fleet creation. The seed uses
`--seed-bindings`; bindings are sorted by device ID, as required by
`crates/goat2-contracts/src/machine.rs:13-21,58-75`, and the fake hello names the same
device (`crates/goat2-parity/mesh-start/fake_pen.py:104`).

In the second normal run the host logged service registered at +79 ms, "pen service
goat2 ended; starting it again later" at +83 ms, and registered again at +30,089 ms.
Probe closes ran from +105 to +2,625 ms, after the first session ended. At +5, +10 and
+20 seconds `/debug/mesh` had no link entries; by +40 seconds it had 200 connected
links, started at +30,092 to +31,372 ms, with no failures in the retained histories.
Those histories do not retain attempts from a removed link. At +40 seconds relaytest
had observed 401 service opens and 201 closes, all `piped`, and no session refusals.
The host waits 30 seconds after a service session ends (`crates/goat2-host/src/pen_service.rs:28-29,78-85`);
this explains the observed delay without a probe-then-redial wait in Pen or the relay.
The cause was a snapshot-generation burst that lagged the 16-line watch buffer: the Pen run
ended 4 ms after registration and the host waited a flat 30-second RETRY. Commit 2829edcba0d
drains the watch continuously, retaining the newest snapshot and reopening an ended watch;
an ended run now restarts with a one-second backoff.
The second diagnostic's Python runner wrote its complete result and reaped its children, but
the shell wrapper exited 2 after the script was edited during execution; a further clean run
synced in 31,666 ms with 400 service opens and 200 probes. Its service ended at +314 ms,
registered again at +30,319 ms, and its 200 retained link dials started at +30,325–31,579 ms
without a recorded failure.

After 2829edcba0d, three unseeded N=20 runs synced in 755, 389 and 721 ms; three
unseeded N=200 runs synced in 4,721, 2,585 and 4,072 ms. Two seeded N=200 runs
synced in 1,600 and 1,359 ms. No host run logged a service end; the three unseeded
and two seeded N=200 runs each reopened the watch once, and N=20 reopened it zero
times. Per-run costs, floors and SID splits are in [the baseline](mesh-start-baseline/RESULT.md).

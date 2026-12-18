# Pen host Rust migration, P2-F: discovery (direct listener, LAN, tailnet serve, mDNS, signed addrs)

## Goal

Lane P2-F of [the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) ("Phase 2", P2-F row), on top of
[P2-A](./2026-12-18-pen-host-rust-migration-p2-a-runtime-control.md). It ports the Go daemon's discovery half into
`crates/goat2-pen-node/src/discovery/`: the direct listener on and off (startup and op `direct.set`), LAN address
hygiene with the self-probe and the LAN diagnosis, tailnet listeners and the Windows `tailscale serve` backend, mDNS
candidates over `goat2-pen-discovery`, the signed `addrs` record and the `addrs` answer, and the LAN advice. It
attaches through P2-A's `Lane` / `Install` as `DiscoveryLane`. Class C4 (a network listener, persisted mesh records
signed by the node, a control op).

## Baseline & Audit Evidence

Baseline: `goat2` at `ac4529f02a` (#6300, P2-A), 2026-12-18.

- Observed (P2-A): `DirectDriver::start` / `stop` run under the link lifecycle lock and must not block
  (`crates/goat2-pen-node/src/runtime/ports.rs`); `start_direct` runs before the control socket serves and is skipped
  once the node failed closed or stops (`runtime/reach.rs`); `finish_fail_closed` and `stop_uplinks` call the driver's
  `stop` (`runtime/failclosed.rs`, `runtime/reach.rs`); `Core::admit` closes admitted handles under the hub lock on a
  view that does not keep them, on the fail-closed state and on shutdown (`runtime/hub.rs`).
- Observed (Go): `startDirect` opens the `GOAT2_PEN_DIRECT` listener synchronously in `Run`, then `startupMDNS`,
  `lanAdviceLoop` and `addrsLoop` (`pen/internal/daemon/daemon.go:683-686`); `endDirect` and `stopMDNS` at the end
  (`:715-716`); `direct.set` through `parseDirectMode` / `setDirect` (`control.go:353-358`, `direct.go:683-766`).
- Observed (Go): the addrs record is `mesh.TypeAddrs` with 0 to 8 canonical addresses (`pen/internal/mesh/record.go:485-496`)
  and `addrs.json` is `{mesh, addrs, n, key}` (`addrs.go:150-162`); Go's `ls --json` lists `addrs` / `addrsN` per
  member (`pen/internal/mesh/view.go:22-25`).
- Observed: `goat2-pen-net`'s `DirectServer` serves `/v1/node`, `/healthz` and `/v1/client/<node>` until its
  `life` token ends; `goat2-pen-discovery`'s `Discovery` runs the shared mDNS socket, browse schedule and
  mesh-filtered cache; neither has daemon wiring.

## Plan

Files: `crates/goat2-pen-node/src/discovery/**`, `crates/goat2-pen-node/tests/p2f_*.rs`, this entry, and three
changes outside the lane's folder that the coordinator authorized (Decisions 6 and 8): one line in
`scripts/lib/os-side-effect-allowlist.ts`, the uplink latch in `crates/goat2-pen-node/src/runtime/relays.rs` and the
close of connections still in HTTP in `crates/goat2-pen-net/src/direct.rs`.

| File | Ports |
|---|---|
| `rules.rs` | `tailscaleIface`, `tailscaleAddr`, `virtualIface`, `tailnetBindIPs`, `virtualOrTunnelIface`, `lanSkip`, `lanAddrs`, `skippedLAN`, `mdnsPrivateAddr`, `dialable`, `directURLs`, `DirectClass`, `serving` |
| `ifaces.rs` | `interfaceAddrs` / `collectIfaceAddrs` (getifaddrs + MTU; `GetAdaptersAddresses` on Windows), `defaultRouteAddr` |
| `direct.rs` | `directState`, `directStatus`, `advertBudget`, `startDirect`, `endDirect`, the driver |
| `listener.rs` | `net.Listen` address rules, `listenFailure` and the `DirectErr*` codes, `relayOnly`, `openDirectLocked`, `closeListenerLocked`, `closeDirectLocked` |
| `modes.rs` | `parseDirectMode`, `setDirect`, `reconcileTailnetLocked`, the tailnet watcher (`tailnetStep`, settle, budget) |
| `serve.rs` | `serve.go`: protect-existing / reject-new route, `tailscale-serve.json`, recheck, `hidewindow` |
| `lan.rs` | self-probe cache, `probeNode`, `verifiedLAN`, `diagnoseLAN`, LAN watch, `directCandidates`, the addrs answer |
| `mdns.rs` | `mdnsRecord`, `startMDNSOnce`, `setMDNSRecord`, `refreshMDNS`, `stopMDNS`, `MDNSPeers`, `directURLsForMember` |
| `addrs.rs` | `advertisedEndpoints`, `addrs.json`, `checkAddrs` / `signAddrs`, `kickAddrsLocked` |
| `advice.rs` | `lanadvice.go` |
| `options.rs`, `mod.rs` | the daemon options and test seams; `DiscoveryLane`, op `direct.set`, the lane task |

## Decisions

1. **Admission.** The whole discovery run registers with `Core::admit` when it starts (`keep = !view.revoked[self]`,
   `close = stop the run`), and so does every listener (`close = cancel its life`). The gate removes them under the hub
   lock, in the same step that publishes the fail-closed state or a view that revokes this node (its own `leave`), so
   nothing registers after it; it calls their close right after that lock is released and before the bus announces the
   change. At shutdown P2-A stops the driver before its own sweep. The run's stop cancels every listener, watcher, probe and the mDNS task and removes the serve
   route; each socket is gone once its server task observed the cancel (the tests assert the refusal). A listener or
   route that would open after the transition is refused by the gate and by the lane's `stopping` flag, both checked
   under a lock.
2. **No lock across a network wait.** The lane keeps Go's two locks: `mu` (`std::sync`, never across `.await`) and
   `op` (async, held across listener closes and Tailscale CLI calls). Neither is a core lock; `mu` is taken after the
   link lifecycle lock and before the direct board, never with the hub. A test holds a Tailscale call open and shows
   `status` and a mesh commit still answer.
3. **Synchronous start, asynchronous rest.** `DirectDriver::start` takes `op` with `try_lock_owned`, opens the
   `GOAT2_PEN_DIRECT` listener synchronously (the first `status` shows it, as in Go) and hands the guard to a task for
   tailnet listeners, a stale serve route, the watchers and mDNS. `stop` (shutdown, fail-closed) never blocks: it marks
   the run ended, cancels it (listeners, watchers, probes, mDNS) and leaves the serve route's removal and the
   listeners' last sockets to tasks the lane's drain awaits before the daemon returns.
4. **A Tailscale call that ends after the run ended takes nothing back.** Every `tailscale serve` call of an addition
   (the reads, `--bg`) ends with the run. The addition is reserved under `mu` with the stop's check before `--bg`;
   from then until the route is installed (under `mu`, with the same check) a stop takes the transaction over: it
   waits until the call is over (returned, failed, or dropped with an aborted handler) and removes the route when it
   is exactly GOAT's, independently of the control handler and within the daemon's drain. The call keeps the
   reservation while it settles a failed `--bg` or removes the route after a failed read, so exactly one of the two
   cleans up and a stop meanwhile finishes what the call could not. The stop owns every route this node named in
   `tailscale-serve.json` (the one in force, one being added, one a call was about to reuse): after an addition under
   way is over, it removes each while Tailscale holds exactly GOAT's forward, and a call whose run ended before it
   installed a route removes nothing itself. The sweep takes `op` first (in its task, never under the link lifecycle
   lock), so a removal already under way finishes and forgets its route before the sweep reads anything: one `off`
   per route, as Go's `endDirect` waits for `op`. No CLI call starts once the run ended, and the
   end wins over a call that is ready in the same poll (biased select). A route left by a drain that ran out is still named in
   `tailscale-serve.json`, which the next start removes (Go's `dropStaleServe`). Typed decoding of `serve status` refuses a member of
   the wrong type, as Go's does, so a malformed answer never reads as a free port.
5. **Seams.** The integrator wires `DiscoveryLane::with_accept(opts, queue)` to P2-D's accept queue and
   `DiscoveryOptions::forget_relay_winner` to P2-D's winner cache; `DiscoveryOptions::from_env` reads
   `GOAT2_PEN_DIRECT_ADDRS`. Tests replace the interface list, default route, self-probe, Tailscale CLI, mDNS
   transport (in-memory bus), the Windows rules and the listen call (Go's `Options.ListenTCP`).
6. **Ratchets.** The default-route read connects an unbound UDP socket (as Go's `DialUDP`) instead of binding the
   wildcard. The wildcard direct listener is the feature itself (Go's `:47021`), so the coordinator approved one
   `os-side-effect-apis` entry for `discovery/listener.rs` (`maxMatches: 2`) rather than hiding the constant. The
   Tailscale child spawns inside `spawn_guard::spawn_locked` with a scrubbed environment and `CREATE_NO_WINDOW`.
7. **Stop fence and drain.** One stop owns the cleanup (a revoke's close and the shutdown may both call it; the second
   returns at once). It sets `ended` first (no spawn, bind, announcement or signature after it), hands every piece of
   its cleanup to the lane's pending set and then raises a fence; the lane task waits for the fence, for an operation
   under way (its Tailscale calls end with the run), then for every tracked task until none is left. The serve route's
   removal at the stop is bounded by the daemon's drain (5 s) minus one second.
8. **Signed addrs at the append.** The signer re-checks, under the mesh writer, that the run has not ended, that the
   set is still the mesh the list was made for and that this node is still a member: a signer queued behind a revoke
   of this node (its leave) or behind the shutdown signs nothing.
9. **LAN advice latch.** Go latches `relayReachedUp` / `relayLastUp` at each uplink transition (`daemon.go:1012-1025`)
   for every slot of the current plan (configured, learned, fallback: `slotConfigured` reads the current slot list).
   The relay board now keeps both, set in `set_uplink` for slots of the current generation (authorized change to
   P2-A's `runtime/relays.rs`), and the advice reads them, so an up that dropped before the advice looked still
   counts. The advice decides and publishes under the hub's lock (Go does both under `relaysMu`): a relay transition
   latches on the board before its own publication takes the hub, so the host never reads an advice older than a
   relay state it already saw.
10. **Connections still in HTTP end with the listener.** `goat2-pen-net`'s `DirectServer` now runs each connection
   still in HTTP as one of its tasks: the end of the server's life closes it and `wait` returns only after it, as Go's
   `srv.Close` does (authorized change to P1-D's `direct.rs`).
11. **No I/O after the run ends.** A listener binds under `mu` with the stop's check (literal addresses only; names are
   looked up first, outside every lock); the mDNS start checks the run again after it built its record (reading the
   interfaces), opens its socket under `mu` with the same check, and starts behind a biased select on the run's end; an op whose run ended while it waited publishes no mode and answers Go's `direct.set while the daemon is not
   running`, and a failure found after the end is not reported over the stop's `off`.
12. **Smaller Go parity fixes.** A listen address that names a host is looked up in the startup task, never under
   the link lifecycle lock; mDNS starts after lan mode is in force (a switch from tailnet included); a probe the run's
   end cut short counts as failed and candidates are dropped when the listeners changed meanwhile (by identity, so a
   listener closed and opened again on the same port counts as changed: the addresses and the listeners are read in one
   step and the listeners held, so no address is compared after an allocator reuse); the unknown-mode
   error quotes as Go's `%q` (`goat2_pen_proto::control::go_quote`).

Wire: `direct.set` answers Go's `DirectSetResult` and Go's error texts; `status` advertises `direct.set/1` and
`direct.mode/1` (and `direct.serve/1` on Windows) once the lane is installed (D9).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/3c65411c` | P2-F thread | `discovery/`, `tests/p2f_*.rs`, this entry; authorized: one allowlist line, `runtime/relays.rs` latch, `goat2-pen-net` `direct.rs` close | see PR (2026-12-18) |

## Verification Proofs

On `goat/3c65411c`, base `ac4529f02a` (macOS arm64, Go 1.26.4 oracle built from this checkout).

- `cargo test --locked -p goat2-pen-node -p goat2-pen-net`: exit 0. Node lib 27 (the lane's units: address rules,
  budget, status projection, typed serve status and malformed answers, listen errors, addrs file, the append check,
  advice; the board latch); `switch` 5, `lanes` 6, `failclosed` 7 unchanged; `p2f_direct` 2, `p2f_failclosed` 6,
  `p2f_candidates` 1, `p2f_advice` 1, `p2f_races` 7, `p2f_addrs_go` 1. Net lib 33 (one new), its integration suites
  unchanged.
- `p2f_direct`: lan / off / lan again / legacy `{"lan":true}` / unknown mode / tailnet with no Tailscale address,
  each answer compared to Go's JSON, each listener checked over TCP (`/v1/node` answers this node; refused after off);
  unverified `direct.set` refused `impl_unverified`; the snapshot stream follows. Windows rules: lan is
  `windows_relay_only`; tailnet adds GOAT's route to a fake Tailscale CLI, names it in `tailscale-serve.json`, removes
  both on off; a port someone else serves is left untouched and nothing listens.
- `p2f_failclosed`: `signout.pending` fails the node closed, the listener is refused, the board is `off` and
  `direct.set` is refused; a self-revoke stops the whole run before any daemon stop (listener, mDNS goodbye heard by a
  peer, `direct.set` answers Go's `direct.set while the daemon is not running`, the owned serve route and its record
  removed); `stop` returns only after the socket is gone; a Tailscale read blocked mid-`direct.set` leaves `status`
  and `commit_mesh` answering, and once the node failed closed no `--bg` is ever sent and nothing listens. Red first
  (round 1): with the late-route guard disabled the blocked-call test failed at its answer check.
- `p2f_candidates`: wildcard listener reported through the listen seam; failed self-probes give `lan_unreachable`
  naming `192.168.77.5`; after a fresh listener the candidates are `[100.100.5.6:p, 192.168.77.5:p]` (`docker0` and the
  failed `en1` left out), the addrs answer decodes to them plus the relay list, the view and `addrs.json` hold the
  signed Tailscale address, mDNS admits the same-mesh peer only, `direct_urls_for_member` appends its mDNS endpoint,
  the peer hears this node's record, and off withdraws everything (an empty record with a higher counter).
- `p2f_races` (round 2, each red on the round-2 head `10a37e9573` and green on the fix): a `tailscale serve` addition
  whose post-add read hangs is finished by the fail-closed stop (route and record gone before any daemon stop, where
  the round-2 head waited out its 10 s read); a post-add read that fails removes the route in the call; an mDNS start
  paused while reading the interfaces when the run ends sends no packet and opens no second listener; and (narrow
  check, red on `a8f6af9032`) a post-add read that fails, then a compensation read that hangs when the node fails
  closed: the stop still removes the route and its record; and (second narrow check, red on `0131c7866f`) a forward
  already in place when a tailnet start's first read is cut short by the fail-closed state: named by this node it goes
  with exactly one `off` call, not named it stays with none; and (third narrow check, red on `059b63dc54` with two
  `off` calls) a `direct.set off` whose removal is paused when the node fails closed: one `off` in all, and the forward
  another program puts back afterwards stays.
- `p2f_advice`: a link driver whose uplink goes up and back to connecting inside its start, before any task runs, on
  a node meant to be reached with a 10-minute window: the first advice is `off` at once.
- `p2f_addrs_go`: Rust signs `127.0.0.1:p`; Go's offline `ls --json` (which verifies every record on load) lists it
  with the same `addrsN`; the Go daemon (direct off, ready descriptor first, killed and reaped if a step fails)
  withdraws it at `n+1` and records that in `addrs.json`; Rust loads Go's record and file and signs its next list at
  `n+2`; Go lists it again.
- `goat2-pen-net` `direct::tests::the_end_of_life_closes_connections_still_in_http`: half a request, then the end of
  life: `wait` returns and the client reads EOF within 2 s. Red first: with the old detached handler it failed (no EOF
  before the 10 s pending timeout).
- `cargo clippy --locked -p goat2-pen-node -p goat2-pen-net --all-targets -- -D warnings`, `cargo fmt --all --check`,
  `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py` and `--manifests`,
  `pnpm check:ratchets` (exit 0; `rust-file-lines-over-1000` 133/134 as on the base, every new file under 750 lines),
  `node scripts/check-discipline.ts` (0 findings), `git diff --check`: clean.
- Review: Astra (`gpt-6.3-astra`, high) round 1 on `b25a7b225b`: CHANGES REQUESTED, 6 P1, 4 P2, 2 P3. Round 2 on
  `10a37e9573`: 3 P1 left (an addition in flight at shutdown, I/O after the run ended at the mDNS and listen start,
  the latch's source filter and the decide-to-publish gap), 2 P2 (two stops, same-port listener identity), 1 P3 (two
  test assertions); all fixed here (Decisions 4, 7, 9, 11, 12; the slow-Tailscale test now expects the op's error).
  Narrow verification on `a8f6af9032`: P1-3, P2-4, P3-6 resolved; P1-1 (cleanup ownership through the compensation
  and a double removal at the install), P1-2 (unbiased selects) and P2-5 (one snapshot, held listeners) partly open;
  fixed here. Second narrow check on `0131c7866f`: those three resolved, one new P1 (a reused named route not removed
  when the run ended before its installation); fixed here (the stop's sweep). Third narrow check on `059b63dc54`: that
  resolved, one new P1 (the sweep raced a removal under way); fixed here (the sweep takes `op`). Its check: see the PR.

NOT RUN: Windows build and tests locally (`ring` needs the MSVC headers for a cross check here); the Windows-only
paths (`GetAdaptersAddresses`, `CREATE_NO_WINDOW`) are covered by `lane=windows` CI.
NOT RUN: the 50-run load proof of the Go-child test (`p2f_addrs_go`) on an idle lane machine; it waits for the
child's ready line before any deadline.
NOT RUN: live multicast mDNS from the daemon and a real Tailscale CLI (P1-E's live test covers the transport).

## Open Gaps

1. The integrator line `daemon.install(&DiscoveryLane::with_accept(DiscoveryOptions::from_env(ch), queue))` in
   `goat2-pen-cli`'s `up` lands with the integration of A+B+C+D+E+F; until then the CLI node keeps P2-A's `failed`
   report.
2. Pushing a freshly signed addrs record to the other members is P2-B's sync (it sees the commit's `ViewChanged`);
   Go pushes right after signing (`checkAddrs` → `pushAll`).
3. The addrs stream's admission (`admitAddrs`, phone slots) is P2-E's and P2-H's; this lane provides
   `Direct::addrs_answer`. The relay list it carries is P2-C's allowed list.
4. The wake kick of the addrs check (`wake.go`) is P2-C's; deletion holds in the LAN advice are P2-G's.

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

Files: `crates/goat2-pen-node/src/discovery/**`, `crates/goat2-pen-node/tests/p2f_*.rs`, this entry, and (authorized
by the coordinator for the wildcard listen, see Decisions) one line in `scripts/lib/os-side-effect-allowlist.ts`.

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

1. **Admission.** Every listener registers with `Core::admit` with `keep = !view.revoked[self]` and `close =
   cancel its life`. The fail-closed state, this node's own `leave` (a self-revoke) and the shutdown therefore end it
   under the hub lock before the bus announces anything; a listener opened after the transition is refused by the gate
   and by the lane's `stopping` flag, both checked under a lock.
2. **No lock across a network wait.** The lane keeps Go's two locks: `mu` (`std::sync`, never across `.await`) and
   `op` (async, held across listener closes and Tailscale CLI calls). Neither is a core lock; `mu` is taken after the
   link lifecycle lock and before the direct board, never with the hub. A test holds a Tailscale call open and shows
   `status` and a mesh commit still answer.
3. **Synchronous start, asynchronous rest.** `DirectDriver::start` takes `op` with `try_lock_owned`, opens the
   `GOAT2_PEN_DIRECT` listener synchronously (the first `status` shows it, as in Go) and hands the guard to a task for
   tailnet listeners, a stale serve route, the watchers and mDNS. `stop` (shutdown, fail-closed) never blocks: it marks
   the run ended, cancels it (listeners, watchers, probes, mDNS) and leaves the serve route's removal and the
   listeners' last sockets to tasks the lane's drain awaits before the daemon returns.
4. **A Tailscale call that ends after the run ended takes nothing back.** If the run ended while `tailscale serve`
   was being asked, the route that call added is removed again and nothing fronts the closed backend (found by the
   red-first check below).
5. **Seams.** The integrator wires `DiscoveryLane::with_accept(opts, queue)` to P2-D's accept queue and
   `DiscoveryOptions::forget_relay_winner` to P2-D's winner cache; `DiscoveryOptions::from_env` reads
   `GOAT2_PEN_DIRECT_ADDRS`. Tests replace the interface list, default route, self-probe, Tailscale CLI, mDNS
   transport (in-memory bus), the Windows rules and the listen call (Go's `Options.ListenTCP`).
6. **Ratchets.** The default-route read connects an unbound UDP socket (as Go's `DialUDP`) instead of binding the
   wildcard. The wildcard direct listener is the feature itself (Go's `:47021`), so the coordinator approved one
   `os-side-effect-apis` entry for `discovery/listener.rs` (`maxMatches: 2`) rather than hiding the constant. The
   Tailscale child spawns inside `spawn_guard::spawn_locked` with a scrubbed environment and `CREATE_NO_WINDOW`.

Wire: `direct.set` answers Go's `DirectSetResult` and Go's error texts; `status` advertises `direct.set/1` and
`direct.mode/1` (and `direct.serve/1` on Windows) once the lane is installed (D9).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/3c65411c` | P2-F thread | `discovery/`, `tests/p2f_*.rs`, this entry, one allowlist line | see PR (2026-12-18) |

## Verification Proofs

On `goat/3c65411c`, base `ac4529f02a` (macOS arm64, Go 1.26.4 oracle built from this checkout):

- `cargo test --locked -p goat2-pen-node`: exit 0 (lib 24 incl. the lane's unit tests: address rules, budget,
  status projection, port states, listen errors, addrs file, advice; `switch` 5, `lanes` 6, `failclosed` 7 unchanged;
  `p2f_direct` 2, `p2f_failclosed` 4, `p2f_candidates` 1, `p2f_addrs_go` 1).
- `p2f_direct`: lan / off / lan again / legacy `{"lan":true}` / unknown mode / tailnet with no Tailscale address,
  each answer compared to Go's JSON, each listener checked over TCP (`/v1/node` answers this node; refused after off);
  unverified `direct.set` refused `impl_unverified`; the snapshot stream follows. Windows rules: lan is
  `windows_relay_only`; tailnet adds GOAT's route to a fake Tailscale CLI, names it in `tailscale-serve.json`, removes
  both on off; a port someone else serves is left untouched and nothing listens.
- `p2f_failclosed`: `signout.pending` fails the node closed and the listener is refused at once, board `off`, and
  `direct.set` is refused; a self-revoke commit closes it; `stop` returns only after the socket is gone; a Tailscale
  call blocked mid-`direct.set` leaves `status` and `commit_mesh` answering, and after the node fails closed the late
  route is removed again and nothing listens. Red first: with the guard of Decision 4 disabled this test fails at
  `p2f_failclosed.rs:175` (the answer showed `100.101.102.103:<port>`).
- `p2f_candidates`: wildcard listener reported through the listen seam; failed self-probes give `lan_unreachable`
  naming `192.168.77.5`; after a fresh listener the candidates are `[100.100.5.6:p, 192.168.77.5:p]` (`docker0` and the
  failed `en1` left out), the addrs answer decodes to them plus the relay list, the view and `addrs.json` hold the
  signed Tailscale address, mDNS admits the same-mesh peer only, `direct_urls_for_member` appends its mDNS endpoint,
  the peer hears this node's record (port, LAN address, Tailscale address), and off withdraws everything (an empty
  record with a higher counter).
- `p2f_addrs_go`: Rust signs `127.0.0.1:p`; Go's offline `ls --json` (which verifies every record on load) lists it
  with the same `addrsN`; the Go daemon (direct off, ready descriptor first) withdraws it at `n+1` and records that in
  `addrs.json`; Rust loads Go's record and file and signs its next list at `n+2`; Go lists it again.
- `cargo clippy --locked -p goat2-pen-node --all-targets -- -D warnings`, `cargo fmt --all --check`,
  `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py` and `--manifests`,
  `pnpm check:ratchets` (exit 0; `rust-file-lines-over-1000` 133/134 as on the base, every new file under 650 lines),
  `node scripts/check-discipline.ts` (0 findings), `git diff --check`: clean.
- 30 consecutive runs of `p2f_direct`, `p2f_failclosed` and `p2f_candidates`: no failure (one race in the test's
  own read of `addrs.json` was fixed by waiting for the file, which Go also writes after the commit).

NOT RUN: Windows build and tests locally (`ring` needs the MSVC headers for a cross check here); the Windows-only
paths (`GetAdaptersAddresses`, `CREATE_NO_WINDOW`) need `lane=windows` CI.
NOT RUN: the 50-run load proof of the Go-child test (`p2f_addrs_go`) on an idle lane machine; it waits for the
child's ready line before any deadline.
NOT RUN: live multicast mDNS from the daemon (the lane runs `goat2-pen-discovery`'s transport, whose live test is
P1-E's).

## Open Gaps

1. The integrator line `daemon.install(&DiscoveryLane::with_accept(DiscoveryOptions::from_env(ch), queue))` in
   `goat2-pen-cli`'s `up` lands with the integration of A+B+C+D+E+F; until then the CLI node keeps P2-A's `failed`
   report.
2. Pushing a freshly signed addrs record to the other members is P2-B's sync (it sees the commit's `ViewChanged`);
   Go pushes right after signing (`checkAddrs` → `pushAll`).
3. The addrs stream's admission (`admitAddrs`, phone slots) is P2-E's and P2-H's; this lane provides
   `Direct::addrs_answer`. The relay list it carries is P2-C's allowed list.
4. The wake kick of the addrs check (`wake.go`) is P2-C's; deletion holds in the LAN advice are P2-G's.

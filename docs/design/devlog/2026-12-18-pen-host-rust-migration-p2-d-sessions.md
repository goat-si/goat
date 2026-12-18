# Pen host Rust migration, P2-D: sessions

## Goal

Lane P2-D of [the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) ("Phase 2", P2-D row; D7a; T4), on
top of [P2-A](./2026-12-18-pen-host-rust-migration-p2-a-runtime-control.md) (`Core::admit`, `Lane` / `Install`, the
traffic and session ports) and X-1 (`goat2-pen-proto` owns `pen/`). It ports Go's `accept.go`, `race.go`,
`sessionmeter.go` and `traffic.go` into `crates/goat2-pen-node/src/sessions/`: the responder handshake and admission,
the session's encrypted link, the dispatch of a confirmed session, the session meter, the traffic window and the
outgoing path race. Class C4 (session admission, revocation enforcement, wire behaviour).

## Baseline & Audit Evidence

Baseline: `goat2` at `ac4529f02a` (#6300, P2-A), 2026-12-18.

- Observed: `sessions/mod.rs` held only the P2-0 owner comment. P2-A's `Install` takes one `TrafficSource` and one
  `SessionSource` (`runtime/install.rs:96-104`), and `status` / `ls` already read them (`control/status.rs:134-247`).
- Observed: `Core` exposes only public keys (`runtime/core.rs:35-44`); the responder needs the private identity, so
  the lane loads `identity.json` at install and checks its node id against `core.keys()`.
- Observed: the host crates have no encrypted session link (Go `session.Secure`, `pen/internal/session/session.go:208-270`);
  `goat2_pen_proto::noise` has the cipher states and `responder` the sans-IO handshake (`responder.rs`).
- Observed: `membership/mod.rs` lists `traffic.report` among P2-B's ops, so P2-D provides the window and
  `TrafficBook::report` and does not register the op (a second registration would refuse the start).
- Observed (Go): `handleOpen` registers member streams with `register` and `viewChanged` closes them 4401
  (`daemon.go:1280-1361`); a dialed session also closes when this node leaves the view (`l.dial && !selfOK`).
- Observed (Go): the session meter counts every record's plaintext through `Secure.Send` / `Recv`, the key confirmation
  included (`session.go:230-268`, `rekey.go:40-61`).

## Plan

Files (the lane's scope only): `crates/goat2-pen-node/src/sessions/**`, `crates/goat2-pen-node/tests/p2d_*.rs`, this
entry. No manifest, lock, `lib.rs`, runtime, control, CLI, Go or workflow change. Every file well under 850 lines
(largest production file `lane.rs`, 307).

- `secure.rs`: `Secure`, a `Link` over a `Conn`: sends serialized from encryption to the link's send (Go's `sendMu`),
  receives serialized and cancel safe, a record that fails to decrypt closes 4400, counters as Go's.
- `respond.rs`: `session.Respond` over `goat2_pen_proto::responder`: one 10 s deadline (4408), 4400 checks, refusals
  with the explained message 2 first, the receive cap raised for every kind but 0x04.
- `accept.rs`: `handleOpen`: admission through `responder::route` in Go's order with this node's PQ policy; the member
  `tcp` stream is P2-D's; every other path goes to the desk of the lane that owns it.
- `desk.rs`: `Desk` (admit after message 1, then serve; a `Ticket` carries a reservation and is dropped when the
  handshake fails), `DeskPath`, `Signals` (revocation cache, service lists, joining-out, the member-relay note).
- `live.rs`: the holds at P2-A's gate (below).
- `tcp.rs`: `serveTCP` with `meterAccepted`: loopback dial within 10 s (4404), splice with half close, linger 0 when the
  peer's stream stopped short of its FIN.
- `meter.rs`, `traffic.rs`: `meterBook` (live plus the last 64 closed) and the 24-hour window with `reportTraffic` and
  `trafficTotals`.
- `race.rs`, `lane.rs`: the initiator (`InitiateHandshake` / `Confirm` with Go's `defaultOpts`: hybrid offer unless
  `off`, the 65536 rekey offer), `ControlStream`, `Sessions::open_member` over `goat2_pen_net::pathrace`, and
  `SessionsLane` (`Lane`): identity, traffic and session ports, the accept loop task.

## Decisions

1. **Every link and session is held at the gate, not only announced.** An accepted link registers with `Core::admit`
   before message 1 is read (kept by every view), so the D7a fail-closed state and the shutdown close it even
   mid-handshake, and a link that arrives after either is closed 4404 before any read. A confirmed member session
   registers its own place (Go's `register`): kept while the view has the peer, or while a desk deferred it (Go's
   `live.deferred` for a sync that carries the peer's own revoke); a dialed one also while this node is a member. A
   registration refused because the peer stopped being a member between message 1 and the confirmation closes 4401. The
   gate's close runs on a spawned task after P2-A releases its lock; no core lock is held across an `.await` (admission
   reads an `Arc<View>`).
2. **Close codes.** A view that drops the session: 4401 (Go). Fail-closed and shutdown: 4404, since the peer is still a
   member and must not read a revocation (Go has no fail-closed state; on shutdown its peers see the uplink go, 4404).
3. **Other lanes serve their paths through desks.** P2-B registers `Mesh` and `Join` (the invite's PSK) and
   `Signals::joining_out`; P2-E `Service` and `listed_anywhere`; P2-H `Client`, `AccountPhone`, `AccountRoomKey`,
   `ServicePair` and `member_revoked`; P2-G `Account` and `CodeJoin`; P2-F `Addrs`; P2-C `member_session_on` and
   `TrafficBook::set_paths`. Without a desk the answer is Go's for a node with nothing there: 4401 for joins and every
   non-member path, the explained `unregistered` for a non-member asking for `goat2` (`clients.go:172-177`), and 4404
   before message 2 for a member stream nobody serves yet (mesh, service, account room key), so the member never reads a
   refusal as a revocation (Go always serves these; the deviation ends when the desks are installed).
4. **One accept queue.** `Sessions::accept_queue()` is Go's `d.accept`: P2-C passes it to `Uplink::new_into`, P2-F to
   `DirectOptions::accept`. The accept loop drains its handlers for up to 5 s after the stop (the gate already closed
   them), then aborts the rest.
5. **Session meter order.** Live sessions are listed in the order they confirmed (Go iterates a map, so its order is
   random), then the closed ones oldest first, as Go.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/204e8d29` | P2-D thread | `sessions/`, `tests/p2d_*.rs`, this entry | see PR (2026-12-18) |

## Verification Proofs

On `goat/204e8d29`, base `ac4529f02a` (Linux x86_64, Go 1.27.4 fixtures built from this checkout):

- `cargo test --locked -p goat2-pen-node` -> exit 0: lib 9 (P2-D's `traffic` report parser and `race::control_stream`
  included), `failclosed` 7, `lanes` 6, `switch` 5 (P2-A's, unchanged), `p2d_go_initiator` 6, `p2d_go_relay` 3.
- `p2d_go_initiator` (Go's own initiator, `session.InitiateHandshake` + `Confirm`, against `Daemon::install(&SessionsLane)`):
  a member's session served through a desk, three pings and pongs, metered under Go's own handshake hash with Go's
  counts (rx 5 records / 1106 bytes: KEM ciphertext, confirmation, pings; tx 3 / 18), peer marked seen; the 3 x 3 PQ
  matrix (prefer and require on both ends hybrid, `off` on either end classical, Rust `require` vs Go `off` refused 4400
  before admission, Go `require` vs Rust `off` a PQ-required bad message 2); refusals: explained `unregistered`, plain
  4401 without the ask, 4401 for a non-member `tcp` and an unserved join, 4404 for an unserved member `mesh`, a client
  desk's explained `unlisted`, a join desk's PSK admitting the joiner (hybrid) and a wrong PSK failing message 2; a live
  session closed 4401 by a committed revoke and the revoked key refused next; `signout.pending` failing the node closed
  closes the live session 4404 and refuses the next link before message 1; the daemon stop closes a live session 4404
  and flushes its meter.
- `p2d_go_relay` (two Go `relay serve --plain` children; node A uplinked to one by a test driver standing in for P2-C):
  node B's race over `[relay where A is offline, A's relay]` wins on A's relay, hybrid, and a TCP stream reaches A's
  loopback echo and back; A's `status` (control socket) shows the closed session with B's node id and the handshake
  hash, and A's `ls` shows 9 bytes each way under B and the relay URL with `trafficSince`; a revoke committed on A
  closes B's live relay session 4401 and B's next race is refused 4401; Go's `goat2-pen pipe` from a third (Go) home
  reaches A through the Go relay, echo byte-equal, exit 0, metered on A as a hybrid session with 14 bytes each way.
- Mutation: with the member hold's membership check removed (`keep` always true) the revoke test fails on its 30 s
  bound; restored, it passes.
- `cargo clippy --locked -p goat2-pen-node --all-targets -- -D warnings` -> exit 0; `cargo fmt --all --check` -> exit 0;
  `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py` and `--manifests` -> `ok, 73 crates,
  0 without a layer, 0 layer violations`; `pnpm check:ratchets` -> exit 0, `rust-file-lines-over-1000` 133 / 134 (the
  base's count; no P2-D file is near 1000 lines), `crate-layer-violations` 0 / 0; `node scripts/check-discipline.ts
  ac4529f02a HEAD` -> 0 findings; `git diff --check` clean.
- NOT RUN: native Windows and macOS (the new tests are `cfg(unix)`, as P2-A's; the Windows Pen job does not list
  `goat2-pen-node`, P2-A Open Gap 4); a Go daemon (`goat2-pen up`) as the peer, which needs P2-B's sync for membership
  (G2).

## Review

Pending: Codex `gpt-6.3-astra` (high, default tier) on `c25e3c0d2e`.

## Open Gaps

1. Integration (outside this lane's files): `daemon.install(&sessions_lane)` in `goat2-pen-cli`'s `up`; P2-C hands
   `sessions.accept_queue()` to its uplinks and P2-F to its direct listener; each lane registers the desks and signals
   of Decision 3, and P2-B serves `traffic.report` with `TrafficBook::report`.
2. Code-join rendezvous links (`rendezvousConn`, `accept.go:116-119`) need P2-G to mark them; until then no such link
   reaches the queue and `Facts::rendezvous` stays false.
3. P1-A-D3 still holds: message 1's payload is decoded by the phone's `SessionPayload` (exact names, no `assertion` or
   `tempWebGrant`). For P2-D's paths a non-canonical payload from a non-Go initiator either closes 4400 where Go would
   admit, or is read by exact name where Go reads the last case-variant member; every Go, phone and web initiator writes
   canonical payloads. P2-H's client admission needs the `SessionPayload` change first.
4. The handshake deadline runs on tokio's clock, not `goat2-pen-net`'s injectable one; Go's test-only `HandshakeContext`,
   `ClientConfirmed` and `ClientEnded` hooks are not ported.

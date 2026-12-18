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
(largest production file `secure.rs`, 335).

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

1. **Every link and session is held at the gate, and the gate cuts them synchronously.** An accepted link registers
   with `Core::admit` before message 1 is read (kept by every view), so the D7a fail-closed state and the shutdown end it
   even mid-handshake, and a link that arrives after either is closed 4404 before any read. A confirmed member session
   registers its own place (Go's `register`): kept while the view has the peer, or while a desk deferred it (Go's
   `live.deferred`); a dialed one also while this node is a member. A registration refused because the peer stopped
   being a member between message 1 and the confirmation closes 4401. The gate's close is a `Cut`: it ends the
   session's local I/O before the commit, the fail-closed transition or the stop returns (every send and receive,
   a desk's included, fails with the cut's code from then on), and the wire close follows on the runtime the session was
   made on. Close callbacks hold only the cut and the link; the session keeps its own place (`Secure::attach`) and
   releases it when its last handle drops, so a caller cannot keep a session while dropping its registration, and a
   session dropped without a close closes its link 1000. Every wait on a session or a handshake gives the cut
   priority over a send or receive that could still complete (`biased`), a link cut while its confirmation was in
   flight never becomes a session, the dispatch to TCP or a desk checks the cut again, a non-member session keeps its
   link's place for as long as a desk holds it, and a later close carries the first cut's code. No core lock is held
   across an `.await`.
2. **Close codes.** A view that drops the session: 4401 (Go). Fail-closed and shutdown: 4404, since the peer is still a
   member and must not read a revocation (Go has no fail-closed state; on shutdown its peers see the uplink go, 4404).
3. **Other lanes serve their paths through desks.** P2-B registers `Mesh` and `Join` (the invite's PSK) and a
   `Signals` with `joining_out`; P2-E `Service` and `listed_anywhere`; P2-H `Client`, `AccountPhone`,
   `AccountRoomKey`, `ServicePair` and `member_revoked`; P2-G `Account` and `CodeJoin`; P2-F `Addrs`; P2-C
   `member_session_on` and `TrafficBook::set_paths`. Signals compose (each lane adds its own; any `true` counts).
   Without a desk the answer is Go's for a node with nothing there: 4401 for joins and every non-member path, the
   explained `unregistered` for a non-member asking for `goat2` (`clients.go:172-177`), and 4404 before message 2 for a
   member stream nobody serves yet (mesh, service, account room key), so the member never reads a refusal as a
   revocation (Go always serves these; the deviation ends when the desks are installed).
4. **One accept queue.** `Sessions::accept_queue()` is Go's `d.accept`: P2-C passes it to `Uplink::new_into`, P2-F to
   `DirectOptions::accept`. The accept loop drains its handlers for up to 5 s after the stop (the gate already cut
   them), then aborts the rest.
5. **Session meter order.** Live sessions are listed in the order they confirmed (Go iterates a map, so its order is
   random), then the closed ones oldest first, as Go.
6. **Nothing is admitted from a non-canonical message 1 (P1-A-D3).** The proto responder decodes the payload with the
   phone's `SessionPayload` (exact names; `assertion` and `tempWebGrant` dropped), Go with `encoding/json`. Every payload
   this decoder accepts and Go closes (a case-variant member Go reads last, such as `V`; an `assertion` or
   `tempWebGrant` Go cannot decode; a repeated member) carries bytes the parsed payload does not account for. The
   payload line's length is known from message 1's length (overhead 97 bytes), so `respond::canonical` requires it to
   equal the parsed payload written back by `serde_json`, which writes every member at its shortest: a line of exactly
   that length holds the parsed members and nothing else. An admission of a non-canonical payload becomes a 4400
   refusal before message 2, where Go closes 4400; refusals keep their own code. Go's HTML escapes (`<`, `>`, `&` as
   `\u003c`...) make a payload longer, so a name holding those characters is refused too (an allowance for them let an
   unescaped name hide a dropped member of the same length); no name P2-D admits (service names, node names, invite
   ids, no name for `tcp`) can hold them, and every Go, phone and web initiator writes the rest canonically.
7. **An outgoing race is held at the gate before its first dial.** `Sessions::open_member` registers the race (kept
   while the member and this node are members) and runs it under a child of the caller's cancel that the gate's close
   cancels; a node that failed closed or stops is refused before any dial (4404), and one that fails closed mid-race
   ends the race (`RaceError::Canceled`). The key confirmation's sends check that cancel first and wait on it with
   priority (the race checks its own cancel only before and after the confirmation), so a race cancelled while a
   confirmation record is held sends nothing more. The race's place is released only after the session holds its own.
8. **Handshake bounds and poisoning.** The responder's 10 s deadline bounds message 2's send as well as the receives;
   the initiator bounds message 1's send, message 2's receive and the confirmation's sends. A send abandoned after its
   record took a nonce cuts the session 4400 (the peer could never decrypt the next record).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/204e8d29` | P2-D thread | `sessions/`, `tests/p2d_*.rs`, this entry | see PR (2026-12-18) |

## Verification Proofs

On `goat/204e8d29`, base `ac4529f02a` (Linux x86_64, 16 cores, Go 1.27.4 fixtures built from this checkout):

- `cargo test --locked -p goat2-pen-node` -> exit 0: lib 10 (P2-D's `traffic` report parser, `race::control_stream` and
  `respond::canonical` included), `failclosed` 7, `lanes` 6, `switch` 5 (P2-A's, unchanged), `p2d_go_initiator` 7,
  `p2d_go_relay` 6.
- `p2d_go_initiator` (Go's own initiator, `session.InitiateHandshake` + `Confirm`, against `Daemon::install(&SessionsLane)`):
  a member's session served through a desk, three pings and pongs, metered under Go's own handshake hash with Go's
  counts (rx 5 records / 1106 bytes: KEM ciphertext, confirmation, pings; tx 3 / 18), peer marked seen; the 3 x 3 PQ
  matrix (prefer and require on both ends hybrid, `off` on either end classical, Rust `require` vs Go `off` refused 4400
  before admission, Go `require` vs Rust `off` a PQ-required bad message 2); refusals: explained `unregistered`, plain
  4401 without the ask, 4401 for a non-member `tcp` and an unserved join, 4404 for an unserved member `mesh`, a client
  desk's explained `unlisted`, a join desk's PSK admitting the joiner (hybrid) and a wrong PSK failing message 2; a
  member's payload sent as written (member order kept) with `"V":2` after `"v":1`, with `"assertion":7`, or with an
  unused `"name":"<<"` and `"V":12345` closed 4400, and the same payload canonical (and reordered) admitted;
  a committed revoke cuts the desk's live session before `commit_mesh` returns (its next send fails 4401 at once) and Go
  reads 4401; `signout.pending` failing the node closed closes the live session 4404 and refuses the next link before
  message 1; the daemon stop closes a live session 4404 and flushes its meter.
- `p2d_go_relay` (two Go `relay serve --plain` children; node A uplinked to one by a test driver standing in for P2-C):
  node B's race over `[relay where A is offline, A's relay]` wins on A's relay, hybrid, and a TCP stream reaches A's
  loopback echo and back; A's `status` (control socket) shows the closed session with B's node id and the handshake
  hash, and A's `ls` shows 9 bytes each way under B and the relay URL with `trafficSince`; a revoke committed on A closes
  B's live relay session 4401 (through a clone of the session after its `Opened` was dropped) and B's next race is
  refused 4401; a stream that ends with FIN gives A's service a clean end, one cut before its FIN a connection reset;
  B's race in progress ends (`Canceled`) when B fails closed, a session B opened earlier (its `Opened` dropped) is
  cut 4404 by B's own transition, and B's next race is refused 4404 with no dial; a race whose hybrid KEM record is
  held when B fails closed ends within 5 s (the race's own bound is 10 s), and releasing the held send afterwards
  sends nothing (2 sends started, 1 done, A confirmed no session); Go's `goat2-pen pipe` from a third (Go) home reaches
  A through the Go relay, echo byte-equal, exit 0, metered on A as a hybrid session with 14 bytes each way.
- Mutations, each restored after: the member hold's membership check removed fails the revoke test; `wr.forget()`
  removed fails the reset test (a clean end instead of a reset); the race's gate hold removed fails the fail-closed race
  test; the canonical check ignored fails the non-canonical test; the confirmation ignoring the cancel fails the held
  confirmation test; the escape allowance restored fails `respond::canonical`'s unit test. Not covered by a
  deterministic test: the `biased` priority of the cut in `Secure` (a cut and a completed send in the same poll; the
  cut is also checked before the send lock, which the revoke test covers).
- Load: both P2-D test binaries 50 times each with `RUST_TEST_THREADS=4` and a busy loop on each of the 16 cores ->
  0 failures on the round-1 head; on the round-2 head the first load run failed 2 of 100 in the fail-closed race test,
  which read the earlier session's cut right after the race ended while P2-A's transition was still closing its holds
  in turn (the test now waits, bounded, for that cut), and the rerun had 0 failures (every Go child and daemon proves
  it started before a deadline is armed).
- `cargo clippy --locked -p goat2-pen-node --all-targets -- -D warnings` -> exit 0; `cargo fmt --all --check` -> exit 0;
  `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py` and `--manifests` -> `ok, 73 crates,
  0 without a layer, 0 layer violations`; `pnpm check:ratchets` -> exit 0, `rust-file-lines-over-1000` 133 / 134 (the
  base's count; the largest P2-D file is 335 lines), `crate-layer-violations` 0 / 0; `node scripts/check-discipline.ts
  ac4529f02a HEAD` -> 0 findings; `git diff --check` clean.
- NOT RUN: native Windows and macOS (the new tests are `cfg(unix)`, as P2-A's; the Windows Pen job does not list
  `goat2-pen-node`, P2-A Open Gap 4); a Go daemon (`goat2-pen up`) as the peer, which needs P2-B's sync for membership
  (G2).

## Review

Round 1, Codex `gpt-6.3-astra` (high, default tier), on `c25e3c0d2e`: CHANGES REQUESTED, 5 P1 and 7 P2, all taken:

- P1: admission used the decoder P1-A blocked for nodes. Decision 6 (canonical length check, 4400) and its test.
- P1: the gate's close only scheduled the wire close (dropped without a runtime), so I/O and desk dispatch could follow
  a revoke. Decision 1's `Cut`: synchronous local cut, runtime captured at registration; test asserts the cut before
  `commit_mesh` returns.
- P1: an outgoing race was held only after confirmation. Decision 7 and its test.
- P1: `Opened` carried the hold beside the session. The session keeps its own place (Decision 1); the revoke test uses
  a clone after dropping `Opened`.
- P1: dropping Tokio's `OwnedWriteHalf` shuts it down (a FIN) before the linger-0 reset. The abort path forgets the
  write half; the reset-vs-clean-end test.
- P2: a cancelled send poisoned silently (now cuts 4400); handshake sends outside the deadline (now bounded); signals
  replaced each other (now compose); the install compared only the signing-derived node id (now the Noise key too);
  the "revoked key refused next" claim with a fresh fixture key (dropped; the relay test proves it with B's key); the
  stop helper ignored the daemon task's result (now asserted); the pipe test's blocking wait owned the kill guard (now
  only the pipes move to the blocking thread).

Round 2, same reviewer (continued conversation), on `21cffcb476`: CHANGES REQUESTED, 3 P1 and 4 P2; it confirmed the
TCP reset and the session-owned hold. All taken:

- P1: the escape allowance let an unescaped `"<<"` hide a dropped `V` of the same length. Decision 6 is now the exact
  serde length; the unit test holds that case, the Go test the escaped one.
- P1: the race's confirmation ignored cancellation and the deadline between its records. Decision 7's priority check;
  the held-confirmation test.
- P1: unbiased waits could resume a send or a buffered confirmation after a cut, and desk dispatch did not recheck.
  Decision 1's `biased` waits, the post-confirmation check and the dispatch recheck.
- P2: a receive error before the cut's code (now the cut's code wins), a later close with another code (now the first
  cut's), the non-member hold on the handler's stack (now on the session), the relay test that only revoked on A (B's
  own fail-closed transition now cuts B's earlier session), and `rawPayload` sorted through `serde_json::Value` (now
  sent as written).

Verification of the round-2 fixes, same reviewer, on `d27f5fa164` (a narrow check of those findings, asked because
the lane's brief requires 0 P0 and 0 P1 from this reviewer while AGENTS.md allows two full rounds): **APPROVE**, all
three P1 resolved, no new P0 or P1. Its remaining P2 (a decrypt failure ignored a cut that won first and closed 4400)
is fixed: the failure closes with the first cut's code, as `Secure::close` does.

## Open Gaps

1. Integration (outside this lane's files): `daemon.install(&sessions_lane)` in `goat2-pen-cli`'s `up`; P2-C hands
   `sessions.accept_queue()` to its uplinks and P2-F to its direct listener; each lane registers the desks and signals
   of Decision 3, and P2-B serves `traffic.report` with `TrafficBook::report`.
2. Code-join rendezvous links (`rendezvousConn`, `accept.go:116-119`) need P2-G to mark them; until then no such link
   reaches the queue and `Facts::rendezvous` stays false.
3. P1-A-D3's other direction stays: a non-canonical payload this decoder refuses (4400) where Go would admit (a
   case-variant `stream`, a repeated member, a port outside u16) is refused here; no Go, phone or web initiator writes
   one. P2-H's client admission needs the `SessionPayload` change (`assertion`, `tempWebGrant`) and a Go-compatible
   raw decoding first, since Decision 6 refuses every payload that carries them, and every name Go wrote with an HTML
   escape (an `account-phone` name may hold `<`, `>` or `&`).
4. The handshake deadline runs on tokio's clock, not `goat2-pen-net`'s injectable one; Go's test-only `HandshakeContext`,
   `ClientConfirmed` and `ClientEnded` hooks are not ported.

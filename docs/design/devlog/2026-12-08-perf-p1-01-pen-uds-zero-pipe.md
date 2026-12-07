# PERF-P1-01: Pen service streams over control.sock (zero pipe processes per peer)

## Goal
goat2-host started one `goat2-pen pipe --node --noise --home @goat2` per Pen stream (cards and mux per peer,
`crates/goat2-host-mesh/src/pen_links.rs` PenServiceTransport, plus `control_plane/transport.rs` PenRaftDialer for
`goat2-raft`). Measured on the owner's MacBook Pro: 20 peers, 39 persistent pipe processes, about 900 MB RSS. Goal: no
process per stream, with zero regression (owner: "절대 회귀는 안된다").

## Baseline
`origin/goat2` 5b45bd1fd14 (2026-12-08).

## Design
- Go: control op `service.dial` (`pen/internal/daemon/servicedial.go`, contract "Service dial", v1.13, feature
  `service.dial/1`). Exact member by nodeId and noisePub text, the same `OpenServicePath` call the exact pipe makes
  (pipe's direct candidates, the node's relays and entitlement), one answer line (`ready` with the pipe's path line,
  `refused`, `failed`, `busy`), then the control connection is the stream.
- Program bytes are framed (4-byte length, zero length = FIN); node bytes are raw with a socket half-close for FIN. A
  socket end without the FIN frame, or after it while the stream runs, aborts the session (a dropped stream is told
  apart from a half-close; Terra plan audit P1-2).
- Streams hold their own 512 places and give the shared control place back (Terra P1-1); the session is registered in
  `d.sessions`, so a member revoke, a JWT revoke kick, losing this node's own membership and daemon stop close it
  (Terra P1-3). Traffic is counted by the node itself under the won path.
- Rust: `crates/goat2-host-mesh/src/pen_dial.rs` `open_pen_service` tries the socket first, after the channel
  check, and falls back to `goat2_mesh::pen::open_service` (the pipe, unchanged) when the node opened nothing: no
  socket, no answer, unknown op or a plain error, `busy`, Windows, `GOAT2_PEN_RELAYS` set. `refused`/`failed`,
  another identity, a malformed answer and the 25 s deadline end without a pipe.
- `goat2-pen pipe` is unchanged (ssh ProxyCommand, other callers); its path line now comes from the shared
  `daemon.PathLine`.

## Code review round 1 (Terra xhigh) and fixes
- P1 stop/revoke could hang with both FINs in and the daemon blocked writing to a program that stopped reading:
  live.abort (run by viewChanged, the JWT kick and daemon ctx) now closes the socket too. Regression test
  TestServiceDialEndsAfterBothFinsWithAFullSocket failed before the fix (revoke 5 s, stop 10 s timeouts), passes after.
- P1 UdsStream::poll_write reported bytes still in a buffer: it now writes the frame header and then the caller's bytes
  straight to the socket (frames span writes). Test every_byte_reported_written_is_on_the_socket_without_a_flush.
- P1 daemon restart: owner/coordinator decision 2026-12-08, option A: service.dial ships on by default with the kill
  switch GOAT2_PEN_UDS_DIAL=0 (pipe for every stream). Test the_kill_switch_turns_service_dial_off.
- P2 a cut-off answer now fails closed (no pipe); P2 the dial-time reader keeps watching for a hangup after early bytes.

## Code review round 2 (Terra xhigh, last round) and fixes
- P1 Windows build: the cfg(unix) attribute covered only one statement of the socket branch; the whole branch is now one
  cfg(unix) block (every uds item is cfg(unix); checked by reading, no Windows target installed here).
- P1 framing under short or cancelled writes: UdsStream now owns a writer task with a 256 KiB queue of whole frames. A
  write queues whole frames and reports exactly those bytes, or takes nothing and waits; the task drains the queue
  without a flush; shutdown always follows; drop ends the task at once (socket end without FIN = abort). Tests
  a_cancelled_write_takes_nothing_and_written_bytes_arrive_without_a_flush, a_short_write_can_be_followed_by_shutdown_at_once.
- P2 early bytes: when the dial ends the node interrupts the dial-time read (read deadline) and hands its bytes over at
  once; more than 64 KiB early ends the dial without an answer. TestServiceDialHandsOverBytesSentDuringTheDial failed
  on 4d4027bd90f (early bytes waited for more, 10 s timeout) and passes now.
- P2 fix-forward, not changed: a socket that ends before any answer byte still falls back to the pipe. The node ends a
  session it opened when its control connection ends (abort, or the daemon died with it), so the pipe never runs next
  to a live session from the same open; at worst the member's program sees one short delivery that closes at once.

## Known difference
A daemon restart ends the streams it carries (pipes outlived it). Inbound streams already ended there; links reconnect
after 125-250 ms, through the pipe while the daemon is down. Accepted by the coordinator (option A) with the kill switch
GOAT2_PEN_UDS_DIAL=0.

## Verification
- `cd pen && go test ./...`: pass. New `pen/internal/daemon/servicedial_test.go` (two real daemons + relaytest):
  relay and direct echo, path line, both nodes count 5/5 under the won path, early bytes, exact-member refusals, no
  program ends after ready, offline fails, drop with and without FIN aborts against a quiet member, revoke ends the
  stream, daemon stop under backpressure returns, busy past the cap with status still served, hangup cancels the dial,
  features. `go test -race ./internal/daemon -run ServiceDial -count=3`: pass.
- `cargo test -p goat2-host-mesh`: see below. New `pen_dial_tests.rs` (stand-in node + recording stand-in goat2-pen):
  UDS stream with 0 pipe starts, 300 KB framed write, early bytes, drop = abort, older node / no node / busy / hangup
  fall back to the pipe, failed/refused/identity/malformed/deadline end with 0 pipe starts, other channel never
  connected, relay override.
- `pen_dial_e2e_tests.rs` (ignored, real binaries): real relay, real nodes a and b, service registered by
  goat2-mesh on a; b's host stream through b's node echoes 200 KB, path = relay URL, b counts it, 0 pipe starts. Run
  2026-12-08: pass.


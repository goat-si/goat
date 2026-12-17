# Pen host Rust migration, P1-D: `goat2-pen-net` (relay client, streams, path race)

## Goal

Lane P1-D of the Phase 0 blueprint ([2026-12-18-pen-host-rust-migration-phase0.md](./2026-12-18-pen-host-rust-migration-phase0.md),
"Lanes P1-A to P1-E", class C3): port Go's relay client (`pen/internal/relay`: `Conn`, `Uplink`, the client socket and
dial race, v2 `Tunnels`, `DirectServer`), the stream splice (`pen/internal/stream`), the traffic meter and window
(`pen/internal/traffic`) and the path race (`pen/internal/pathrace`: the pure plan in `src/pathrace/plan.rs`, D3, and the
runtime) into `crates/goat2-pen-net`, with every timer on an injected clock and a constants table that cites each Go
`path:line`. Done: the lane's gate passes on the PR head and the PR is open against `goat2`. No host, CLI or daemon wiring:
P2 lanes use this crate.

Owned files (blueprint P1-D row): `crates/goat2-pen-net/**`, `pen/conformance-vectors/host/net_test.go`, `net-*.json`, this
entry. Not touched: other `goat2-pen-*` crates, `goat2-mobile-transport`, `goat2-client-ffi`, `apps/mobile`, `pen/` outside
the two `net` files, `Cargo.toml`, `Cargo.lock`, workflows.

## Baseline & Audit Evidence

Baseline `origin/goat2` at `62b313f8f6` (P1-0 scaffold, #6279). Go read at that commit (observed): `relay/conn.go` (201
lines), `uplink.go` (617), `socket.go` (623), `tunnel.go` (650), `direct.go` (739), `stream/stream.go` (284),
`traffic/meter.go` + `window.go` (230), `pathrace/pathrace.go` (577), plus the uplink replacement defaults the daemon passes
(`daemon/daemon.go:958-959`). The phone's Rust plan (`goat2-mobile-transport/src/pen/pathrace.rs`) differs from Go in one
place: it keeps fallback relays out of a race with no relays of its own; Go takes them (`pathrace.go:239-245`). This port
follows Go; vector 04 has no case that tells them apart.

## Decisions

- **Injected clock** (`src/clock.rs`): every sleep, deadline and timestamp goes through `Clock` (`SystemClock` on tokio,
  `ManualClock` in tests: time moves only on `advance`, `wait_for_sleepers` is event driven). Go's monotonic-versus-wall
  sleep detection (`tunnel.go:511-512`) maps to `now()` versus `wall()`; `ManualClock::advance_wall` simulates a device
  sleep. Backoff jitter is injected too (`fixed_jitter` in tests).
- **Constants table** (`src/limits.rs`): 59 rows, each with its Go `path:line` and a piece of that line's text; a unit test
  reads each cited Go line and requires the text, and `tests/net_conformance.rs` compares every exported value with
  `net-constants.json`, which Go writes from its own packages (`net_test.go`). One third-party wait is outside the table:
  coder/websocket's 5 s close-handshake wait (`WS_CLOSE_HANDSHAKE_WAIT`, cited to `github.com/coder/websocket@v1.8.14/close.go:185,199`).
- **Cancellation**: Go's `context.Context` is `clock::Cancel` (hierarchical, idempotent). A dropped future runs Go's
  deferred cleanup through drop guards: a dropped uplink run fails its sessions 4404 and reports down (`Live`), an
  unclaimed raced socket closes 1000 (`Claim`), an unopened tunnel stream leaves its tunnel (`OpenGuard`), and a tunnel
  session's CLOSE finishes in its own task.
- **Credentials**: the uplink sends an entitlement or a custom `Authorization` header, and renews in band, only to `wss`
  or loopback `ws` (`uplink::credentials_allowed`). Go's uplink sends to any URL and relies on the daemon to configure
  only such relays (`daemon/shared.go:204-210`); this crate's constructor takes any URL, so it checks itself.
- **Links**: `conn::Link` (send, receive, close) and `conn::Conn` (queue limit, path label, sid, peer key, `authenticated`)
  are object safe, so P2 runs Noise over uplink sessions, client sockets, tunnel sessions, direct sessions or pipes alike.
- **Path race runtime** is generic over a `PathDialer` and a `Pending` handshake (`StartFn`), so this crate needs no Noise;
  P2-D supplies the Noise initiator. The relay-winner cache is an instance the node owns (Go keeps a package global) and
  forgets its oldest entry at the bound (Go forgets an arbitrary one).
- **Direct listener** runs on hyper with the WebSocket upgrade done by hand (tungstenite `derive_accept_key`), TCP caps
  counted from accept to close (`CountedTcp`), handshake buckets on the injected clock.
- **Module split** to stay under the 1000-line ratchet: `ws.rs` (WebSocket plumbing shared by every socket),
  `direct/session.rs`, `uplink/mux.rs`; `socket` re-exports the public plumbing types.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/a7bb0faa` | P1-D lane | `crates/goat2-pen-net/**`, `net_test.go`, `net-*.json`, this entry | see PR (2026-12-18) |

## Verification Proofs

Observed on the lane branch (base `62b313f8f6`), macOS arm64:

- `cargo test --locked -p goat2-pen-net` -> 32 unit + 6 conformance + 11 live Go relay + 12 path race + 13 timer tests, 0 failed.
  - The live Go-relay tests wait for the uplink's first pong before a client dials (the relay answers a ping only after
    it read the challenge answer), and the 10 MiB transfer runs through splices over the relay session (512 KiB credit
    window), as production streams do.
  - Live, against a `goat2-pen relay serve --plain` child built from this checkout (scratch `HOME`,
    `scrub_host_runtime_env`, ready line read before any deadline): uplink authentication and sessions both ways with close
    codes and 4404 for an absent node; 4403 when the relay refuses the answer (`--public-origin` another host), with
    `on_auth_rejected(403)`; replacement 4409 (strict uplink stops) and the 4409 backoff on the injected clock (10 s step,
    no redial at 9 s, takeover at 10 s); 10 MiB each way with acks and no 4402 or 4408; exactly 1 MiB passes, 1 MiB + 1 closes
    1009; a second pending message or a first message over 4096 bytes closes 4408; v2 on (probe, three sessions on one
    tunnel, per-session close) and off (404, sockets); the dial race wins past a relay that closes 4404.
  - Timers on `ManualClock` (fake relay or the crate's own listener): backoff 500 ms doubling to 30 s at the top of the jitter
    window and 250/500 ms at the bottom, reset after an uplink that lasted more than 10 s; watchdog at exactly two ping
    intervals, none while pongs arrive; in-band renewal (no offer, bad token, ok, refused); direct handshake buckets (64 per
    address, 16/s; 256 in all, 64/s), first-message 3 s, pending 10 s, empty 4400, oversize 1009, keepalive 15 s + 10 s pong
    -> 4408; tunnel idle close at 30 s and a fresh tunnel after a 2 s wall-clock jump.
  - Path race on `ManualClock`: direct head start 100 ms, a relay win starts the next race at once and a direct win clears it,
    primary head start 150 ms, fallback 250 ms or at once after every caller relay failed, relay 4401 ends the race and a
    direct 4401 does not, explained refusal on a direct path ends it, Go's failure priority, a cancelled owner records no winner.
  - Conformance: `04-pathrace-selection.json` (dedup, schedule, transitions), `pen/protocol/vectors/stream.json` (records; every
    reject case through the real splice and its close code), `net-constants.json`, `net-traffic.json` (a 534-step Go script
    of `traffic.Window`), `net-direct.json` (`PrivatePeer`, zoned IPv6 included); 8 MiB each way through two splices.
- Review round 1 regressions (each test failed with its fix reverted, then passed with it): a dropped uplink run fails
  its session 4404 and reports down (live); a WebSocket ping before the challenge does not end authentication; the
  direct keepalive ignores a stale and a mismatched pong (a data message after each pong orders the check); a losing
  handshake ends with the race and its link closes 1000; a failed confirmation closes the winner 1000 (relay) or reports
  a direct path error; a tunnel that receives an OPEN ends 4402 and the relay receives that close; a refused upgrade
  whose body arrives after its headers is still not-live-member. Also added: credentials never go to plaintext `ws` off
  loopback (headers and renewal), the v2-off probe is waited for and marked for an hour, the dial race closes a
  connected loser 1000 and settles with it, the pending-timer test receives the first message before moving the clock,
  owner cancellation just before and during confirmation.
- Red before green: `a_direct_client_that_stops_answering_pings_is_closed_4408_after_the_pong_timeout` failed before
  `DirectConn` stopped its pending timer on the answer (Go `direct.go:638`); mutation: with uplink acks disabled the 10 MiB
  test fails with 4408 (restored afterwards).
- `cargo clippy -p goat2-pen-net --all-targets --locked -- -D warnings` -> exit 0; `cargo fmt --all -- --check` -> exit 0.
- `cd pen && go vet ./conformance-vectors/host/... && go test -count=1 ./conformance-vectors/host/...` -> ok.
- `python3 scripts/check-layers.py --manifests` -> ok; `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings;
  `git diff --check origin/goat2 HEAD` -> clean; `pnpm check:ratchets` -> see the PR body for the head run.

- Loaded run on a Linux lane machine at `aa677a56f6`: 50 of 50 runs of `cargo test --locked -p goat2-pen-net --tests` with
  `RUST_TEST_THREADS=4` and a busy loop on each of 16 cores (the AGENTS.md proof for tests that start a child and bound it
  with a deadline). Earlier loaded runs and what they found are under Review.

NOT RUN: Rust dial through the Go relay to a Go daemon's registered echo service (needs a Noise session the daemon admits:
a member join or a service pairing, P1-A initiator plus P2-E); native Windows runs (C-2); in-band renewal
against a Go relay with entitlement keys (covered by the fake relay only); a Go client dialing the Rust direct listener.

## Review

Round 1, Codex `gpt-6.3-astra` (high, default tier), on `1af01aa7e6`: CHANGES REQUESTED, 1 P0, 11 P1, 4 P2. All accepted:

- P0: the uplink sent its entitlement (and renewed) over plaintext `ws` to any host. Fixed: `credentials_allowed` for the
  upgrade headers (custom `Authorization` included) and `refresh_auth`.
- P1: cancellation by drop stranded resources in the uplink run, the socket dial race, the path race (losing handshakes,
  a failed confirmation) and tunnel OPEN and CLOSE. Fixed with the guards above, a race-decision branch on every
  handshake and a 1000 close of a winner whose confirmation fails.
- P1: direct keepalive took any pong; direct close could exceed 2 s. Fixed: per-ping payload matched to its pong; one
  2 s deadline for the close frame and the peer's answer, then the socket's life ends (aborting writes and the pong wait)
  and the write half is dropped.
- P1: a refusal body split from its headers lost not-live-member. Fixed: the stream comes back after a refused upgrade
  and the rest of the body is read (Content-Length, or to a chunked end, capped at 256 bytes).
- P1: control frames before the challenge ended authentication; a tunnel's 4402 (and 1009) close could be dropped
  before it was written; the client socket's 4408 overflow close likewise. Fixed: read on past control frames within the
  deadline; the close is written before the reader drops the socket.
- P1: four tests did not prove their claims. Fixed as listed under Verification Proofs.
- P2 (fixed forward): one deadline for a probe's ping and pong; the tunnel entitlement callback runs outside the pool
  lock; `Metered::settle` releases at the first idle moment (one-shot waiters, as Go); the Go relay child's kill guard is
  installed before its readiness wait.

Round 2, same reviewer, on `ae0a4034bb`: CHANGES REQUESTED, P0 confirmed fixed; 5 P1 in the round 1 fixes and 4 test
proofs, 2 P2. All accepted and fixed in `559eab4a38`:

- Refusal bodies are decoded (Content-Length, chunked, until close), bodyless answers (1xx, 204, 304, length 0) read
  nothing, and the extra read is bounded by 3 s on the injected clock (coder/websocket `dial.go:149-161`).
- An unclaimed pending handshake aborts itself 1000 (`Unclaimed`); the winner's link is closed 1000 if the race is dropped
  between the handoff and the returned session (`WinnerLink`).
- `ClientConn::close` runs in its own task (a dropped caller cannot strand the socket); a tunnel OPEN runs to its end in
  its own task and a stream its caller abandoned is closed 1000; an empty tunnel whose pool is gone ends.
- Reader flushes end with the socket's life, so the direct close bound is not held by a flush.
- Tests: the offline relay's trace event is no longer asserted in the winner test; timer barriers are event driven
  (dropped `ManualClock` sleeps wake waiters); owner cancellation asserts `[confirm]` versus `[abort 1000]`; the direct
  first-message timer checks the received count (Go stops it synchronously). P2: the early-ping fixture checks the 96-byte
  answer; `settle` prunes waiters that gave up.

A loaded run on a Linux lane machine (`ae0a4034bb`, `RUST_TEST_THREADS=4`, a busy loop on each of 16 cores) failed 5 of 9
runs before it was stopped: under load a client could dial before the relay had read the uplink's answer (4404), the
dial-race trace raced (the round 2 test finding), and the raw 10 MiB test, which had no flow control, hit the Go relay's
per-session window (4408) when the node read slowly. All three were test faults, fixed above.

Round 3 runs past the AGENTS.md two-round default because the lane brief requires the reviewer's 0 P0 / 0 P1 result.
Round 3, same reviewer, on `559eab4a38`: 0 P0, 2 P1, both fixed: an opened tunnel stream travels to its caller inside
a close-on-drop guard (`UnclaimedStream`), so a receiver dropped before it reads still closes it 1000; the tunnel timer
test waits for the relay's authentication and for the idle timer to be armed (tunnels on their own injected clock). The
loaded run on `559eab4a38` passed 49 of 50: the one failure was the backoff helper reading the earliest timer while
the previous socket's watchdog was still going away; it now waits, event driven, for the expected backoff
(`ManualClock::wait_for_next_sleep`).

Round 4, same reviewer, on `0507d6656a`: APPROVE, 0 P0 and 0 P1. Fix forward (P2): a dedicated test for an abandoned OPEN
hand-off; drop guards that spawn only inside a runtime (`Handle::try_current`) do nothing when dropped outside one;
`WinnerLink` closes a link the error paths already closed (idempotent). After the approval one test-only commit
(`aa677a56f6`) made the tunnel timer test read the node's sessions in any order: the loaded run on `0507d6656a` (49 of
50) showed it waiting on a session in an assumed order.

## Open Gaps

1. Relay sockets do not use proxies from the environment (Go's `relayHTTP` honours `HTTPS_PROXY`/`NO_PROXY`); direct dials
   never do, as in Go. Next: P2-C decides whether the Rust node needs it before the default flips.
2. The direct listener enforces the 4096-byte first-message limit after reading the message (tokio-tungstenite cannot change
   a socket's read limit), so a pending socket may buffer up to 1 MiB before it is closed 1009; HTTP header and request
   bounds are one 10 s bound on the injected clock plus hyper's 8 KiB buffer instead of Go's separate server timeouts.
3. The Go daemon echo scenario above, as part of P2-E.
4. Gate X-2 moves `pathrace/plan.rs` into `goat2-pen-proto` and replaces the phone copy (D3).

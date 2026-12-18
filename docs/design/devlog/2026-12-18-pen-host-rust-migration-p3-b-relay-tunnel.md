# Pen host Rust migration, P3-B: the relay's v2 tunnel

## Goal

Lane P3-B of [the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) ("Phase 3"), on the scaffold of
[P3-0](./2026-12-18-pen-host-rust-migration-p3-0-scaffold.md): port `/v2/tunnel/<nodeId>` of the Go relay
(`pen/internal/relayserver/tunnel.go`, the tunnel branches of `relayserver.go`, and `offerTunnelFrame` /
`offerTunnelFrameWith` of `outq.go`) into `crates/goat2-pen-relay/src/tunnel/` with Go's wire behaviour: SID
remapping between client SIDs and room SIDs, the OPEN bucket (burst 128, 64/s), the rejected-open bucket (burst 16,
1/s) past which the tunnel closes 4429, per-stream refusal, and stream and tunnel teardown with Go's close codes. As
P3-0 set out, P3-B lands components the room core calls; P3-A wires them in. Class C3 (a new component other lanes
implement a trait for, relay protocol behaviour; no dependency, manifest or lock change). Go stays the oracle; `pen/**`
is untouched.

## Baseline & Audit Evidence

Baseline: `goat2` at `63f13bd1` (#6331, over P3-0 #6333), 2026-12-18.

- Observed: `crates/goat2-pen-relay/src/tunnel/mod.rs` held P3-0's `TunnelConfig` (Go's defaults, tested) and
  nothing else; `crates/goat2-pen-relay/tests/` did not exist. No P3-A or P3-C pull request was open
  (`pull_request.list`, open, 2026-12-18), so the seam to the room is defined here.
- Inferred from reading `tunnel.go` (334 lines at `63f13bd1`): every tunnel function runs under `room.mu` and reaches
  room, queue, budget, metering and traffic state: `acceptTunnel` calls `checkClientAccount` and the timers
  (`:70-96`); `openTunnelStream` (`:137-211`) reads the tunnel's `sent - acked`, reserves on `t.out` and on the
  uplink's queue, calls `admit`, `makePendingRoomFor` (which may end this tunnel's own streams through `endSession`),
  `nextSid`, `trafficStart`, `trackTunnelStream` and `addPending`; `closeTunnelStream` (`:236-269`) calls
  `removeClient` and `finishTunnelStreamTally`. The tunnel branches of `relayserver.go`: `toClient` (`:1886-1906`),
  `dropUplink` (`:2041-2043`), `fail` and `closeSock` (`:2048-2067`), `peerGone` (`:2118-2124`), `Close`'s
  going-away mark (`:1242-1249`).
- Observed: `goat2-pen-proto` already has `MuxFrame` (Go's `wire.Frame`) and the close codes; Go's
  `relay serve` takes `--enable-v2-tunnel` (`pen/internal/cli/relaycmd.go:268`) and leaves the other tunnel settings
  at their defaults.

## Decisions

- **One trait as the seam** (`tunnel/ladder.rs`). Each Go tunnel function is a Rust function over
  `TunnelRoom`, which P3-A's room implements under its lock. Every trait method is one step Go takes on state another
  lane owns, documented with the Go code it stands for (`reserve_tunnel_close` = `t.out.reserve(sessionFrameCost)`,
  `make_pending_room_for` = `makePendingRoomFor(t.ip, t)`, `start_stream` = `tunnel.go:182-210` less the two lines the
  tunnel keeps, and so on). The functions hold no borrow across trait calls, so a step that comes back into the same
  tunnel (an evicted pending stream of the opener, a deadline) works as Go's pointer code does. The room's handles
  are associated types (`Id` for a tunnel socket, `Session` for a stream's session, Go's `*sock`).
- **What the tunnel keeps** (`tunnel/state.rs`, `Tunnel<S>`): open streams by client SID (room SID and session
  handle), both buckets and `closeWire`. A stream is in the map exactly while Go's `closed` is false and
  `tunnelHeld` true (both change together in `closeTunnelStream`), so the map stands for both flags. Everything else
  on a tunnel socket (`closed`, `sent`/`acked`, timers, the control flag, the queue) stays on P3-A's socket.
- **Go's order, including hooks.** `close_stream` runs retire, record the default end (`relay`), finish the tally,
  `OnEnd("client")`, then the CLOSE frame or the unreserve, as `tunnel.go:236-269`. `note_stream_end` is "set if
  unset" without a `closed` check, because Go's default at `tunnel.go:250-252` runs after `st.closed = true`.
- **Teardown order of a tunnel's streams** is by client SID (a `BTreeMap`). Go walks a map in random order, so any
  fixed order is Go-compatible; the Go-parity test compares one step's frames as a multiset for that reason.
- **`frame::decode` borrows the payload** with Go's `DecodeFrame` rules, so a DATA frame up to a relay message is not
  copied before forwarding; `frame::write_data_frame` is `offerTunnelFrameWith`'s layout (client SID in the header,
  accounting by room SID) for P3-A's queue, and `delivered_from_node` its `itemTunnel` count.
- **Bucket clock.** `TokenBucket` (Go's `tokenBucket`, `quota.go:50-71`) takes `std::time::Instant`: Go subtracts
  two `time.Now` readings, which uses the monotonic clock, and tests step a base instant as Go's tests step
  `fakeClock`. The room supplies the instant (`TunnelRoom::now`, Go's `traffic.clock()`). P3-C may reuse the type
  for quotas.
- **`CLOSE_FRAME_WIRE` and `SESSION_FRAME_WIRE`** (`relayserver.go:1641-1644`) are defined in `tunnel/frame.rs`
  because the tunnel's `closeWire` needs them and the crate root is P3-A's; P3-A can use them from there.
- **`EndedBy`** (`client`, `node`, `relay`, `uplink`: Go's `endedBy` strings) lives in `tunnel/ladder.rs`; P3-A may
  hoist it when the client path needs it too.
- **Where a new stream enters the map.** Go puts the stream in `t.streams` before it arms the pending deadline and
  pushes the OPEN (`tunnel.go:206-210`); here `start_stream` (the room's steps) runs first and the tunnel inserts the
  stream after it returns, because the room creates the session handle. Nothing reads `t.streams` between those steps
  under the room's lock, so the order is not observable (review round 1, P3).

## Plan (as landed)

| File | Ports |
|---|---|
| `src/tunnel/mod.rs` | module docs and re-exports; `TunnelConfig::limits` and `TunnelLimits` (settings resolved per call, as Go reads `Server` each time) |
| `src/tunnel/bucket.rs` | `tokenBucket` (`refill`, `full`) and the take of `allowTunnelOpen` / `consumeTunnelReject` |
| `src/tunnel/frame.rs` | `DecodeFrame` for tunnel frames, `sendable`, the uplink code rule, CLOSE/OPEN frames, `offerTunnelFrameWith`'s layout, `delivered` for `itemTunnel` |
| `src/tunnel/state.rs` | the tunnel fields of `sock` |
| `src/tunnel/ladder.rs` | `acceptTunnel`, `onTunnelFrame`, `openTunnelStream`, `rejectTunnelStreamReserved`, `consumeTunnelReject`, `closeTunnelStream`, `closeTunnel`, `closeTunnelWithUplinkCode`, the tunnel branches of `toClient`, `endSession`, `closeAs`, `fail`, `closeSock`, `dropUplink`, `peerGone` and `Close` |
| `tests/p3b_support/mod.rs` | a model room: Go's `makePendingRoomFor`, `nextSid`, `toClient`'s promotion, `onClientData`'s offline and pending rules, `sendClose`, `endSession`, `closeAs`, `onUplinkFrame`'s CLOSE path and `dropUplink`, implementing `TunnelRoom`, with reservation and leak invariants checked after every step |
| `tests/p3b_tunnel.rs` | 20 scenarios: Go's tunnel tests ported (`quota_tunnel_scale_internal_test.go`: lifecycle, protocol errors, stream cap, the reject bucket's decay) and every tunnel branch; the mux vectors of `pen/conformance-vectors/02-wire-frames.json` |
| `tests/p3b_go_parity.rs` | 3 differential scenarios against a Go `relay serve --plain --enable-v2-tunnel` built from this checkout |

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/p3-b-relay-tunnel` | P3-B thread | `crates/goat2-pen-relay/src/tunnel/**`, `crates/goat2-pen-relay/tests/p3b_*`, this entry | see PR (2026-12-18) |

## Verification Proofs

On the P3-B branch, base `63f13bd1` (the PR carries the exact head):

- `cargo test --locked -p goat2-pen-relay` -> exit 0: lib 24 passed (P3-0's 17, plus the tunnel's bucket, frame and
  `limits` tests), `tests/p3b_tunnel.rs` 20 passed, `tests/p3b_go_parity.rs` 3 passed (the Go relay built from
  `pen/`), doc tests 0; 0 failed, 0 ignored.
- `cargo clippy --locked -p goat2-pen-relay --all-targets -- -D warnings` -> exit 0. `cargo fmt --check` -> exit 0.
- `python3 scripts/check-layers.py --manifests` and `cargo metadata --format-version 1 --no-deps --locked | python3
  scripts/check-layers.py` -> exit 0 (both). `git diff --check 63f13bd1..HEAD` -> clean.
- `node scripts/check-discipline.ts` -> `discipline: 0 finding(s)` (the first draft had two fixed sleeps in the Go
  parity test; the uplink's readiness is now proven by a probe tunnel's OPEN for SID 0, which Go closes 4404 while the
  node is offline and 4402 once it is online, and the end-of-scenario silence check is a bounded receive).
- AGENTS.md "Tests with a fake child and a short deadline": the Go relay child proves it started (its listening
  line, bounded at 60 s) before any deadline, and is killed and reaped on drop from the moment it is spawned. 50 runs
  of `p3b_go_parity` and `p3b_tunnel` under CPU load on a 4-core Linux lane machine (`RUST_TEST_THREADS=4`, a busy
  loop on every core, load average 8.6) -> `pass=50 fail=0`; no relay child or busy loop left afterwards.
- Fail first: with `src/tunnel/` as on the base (P3-0's `mod.rs` only), the `p3b_*` tests do not compile (E0425,
  `accept`, `on_frame`, `forward`, `peer_gone` and the other tunnel paths missing from `tunnel`).
- The tests catch planted bugs: an uplink CLOSE carrying `sendable(code)` instead of Go's 1000-4999 rule fails
  `p3b_go_parity_lifecycle_and_close_codes` and `p3b_client_close_codes_reach_the_uplink_as_go_maps_them`; own
  pending evictions that no longer spend the reject bucket fail `p3b_go_parity_pending_evictions_and_the_reject_bucket`,
  `p3b_own_pending_evictions_spend_the_reject_bucket` and the tie-eviction scenario. Both restored before commit.
- Go-parity coverage, observed against the Go relay step by step: SID mapping both ways (including 50,000-byte DATA
  each way), client CLOSE codes 999/1001/1006/3000/4000/5000 toward the uplink, node CLOSE codes 1001/2999/4999 toward
  the tunnel, frames for unknown or closed SIDs ignored, a tunnel closing 4000 and one dropping (1006), the uplink
  dropping (tunnel 4404), a tunnel to an offline node (4404), nine malformed or duplicate frames (4402 with an uplink
  CLOSE per stream), and the per-node pending cap across two tunnels: another tunnel's eviction costs nothing, sixteen
  own evictions pass, the seventeenth closes the tunnel 4429 with an uplink CLOSE for each of its 97 remaining streams.
  Each socket's events are compared in order; only a run of CLOSE frames toward the uplink is compared as a set (Go
  walks a tunnel's streams in map order). The model's bucket clock follows real time during these scenarios, as Go's
  does, so a slow step refills both buckets alike.

NOT RUN: the stream cap and the OPEN rate against the Go relay (`relay serve` has no flag for `MaxTunnelStreams` or
the OPEN rate, and the 64/s refill makes a 129-OPEN burst timing-dependent over a socket); both run on the model
room with a stepped clock, as Go's own tests set them on `Server`. NOT RUN: a native Windows or macOS build (Linux
here); the Go-parity test is `#[cfg(unix)]`. NOT RUN: `ci:rust-test` and `ci:rust-full` (labels are the
coordinator's call; this PR carries none). NOT RUN: G3 (the relay does not serve yet).
NOT RUN: `pnpm check:ratchets` (`scripts/check-ratchets.ts` needs the `typescript` package, and this scratch clone has
no `node_modules`); the largest new file is `tests/p3b_tunnel.rs` at 664 lines, under the 1000-line ratchet.

## Review

Round 1, Codex `gpt-6.3-astra` (high, default tier), on `661e6605`: APPROVE, 0 P0 and 0 P1, with its own fresh
`cargo test` (24 + 3 + 20), clippy, fmt and `diff --check` runs. Its P2 and P3 items, all in this lane's test files
except one design note, are handled here:

- The model room now asserts that, while the uplink is online, a session holds its uplink CLOSE reservation exactly
  while it is live (`relayserver.go:1857-1864,2014-2023`).
- The model's `mayForward` refusal ends the session 4430 and `finishOverCap` ends every metered stream 4430, as
  `meter.go:461-513` do; the forwarding scenario no longer uses a session after the cap and shows a control stream
  spared.
- The Go-parity comparison keeps order on every socket except runs of uplink CLOSEs, and the model's clock follows
  real time, so the seventeen own evictions no longer rely on finishing within one second.
- The Go child is reaped even when its listening line is missing or malformed.
- The insertion order of a new stream is recorded under Decisions (not observable under the room's lock).

## Open Gaps

1. Wiring (P3-A): the room core implements `TunnelRoom`, keeps `Tunnel<S>` on each tunnel socket, routes a tunnel's
   binary messages to `tunnel::on_frame`, a node DATA for a stream's room SID to `tunnel::forward` after promotion and
   quotas, a node CLOSE to `tunnel::close_stream_as(.., EndedBy::Node)`, and calls `uplink_dropped`, `fail`,
   `close_sock`, `peer_gone` and `note_going_away` where Go's `dropUplink`, `fail`, `closeSock`, `peerGone` and
   `Close` do. `offerTunnelFrameWith` on its queue uses `frame::write_data_frame` and counts written frames with
   `frame::delivered_from_node`. `trackTunnelStream` and `finishTunnelStreamTally` are host steps
   (`start_stream`, `finish_stream_tally`) because the session tally (`traffic.go`) is P3-C's type.
2. The upgrade's tunnel parts stay with their owners: `EnableV2Tunnel` answering 404 (P3-A, `route` already maps
   `/v2/tunnel/`), the `pen-v2` subprotocol and WS tickets (P3-C), and text messages on a tunnel (ping, ACK) through
   the shared socket path (P3-A).
3. Once P3-A serves the relay, the same differential scenarios can run against the Rust relay over sockets (P3-E's
   harness, G3).

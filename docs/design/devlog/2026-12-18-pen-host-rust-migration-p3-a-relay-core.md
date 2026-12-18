# Pen host Rust migration, P3-A: relay core (transport, budget, room)

## Goal

Port the core of the Go Pen relay (`pen/internal/relayserver`) into `goat2-pen-relay`, in the three folders P3-0 gave
lane P3-A (`src/transport/`, `src/budget/`, `src/room/`), with byte-level and behavioural parity against the Go
relay. "Done" means a Rust relay that a listener can serve through `RelayService` and that answers every request,
frame and close the way `goat2-pen relay serve` does when no entitlement verifier, JWT verifier, traffic log, meter,
quota, push service or v2 tunnel is configured. Those handles and the routes behind them belong to P3-B, P3-C and
P3-D and are wired in later, as the P3-0 entry's "Integration order" gap says.

Class C3 (a new shared core behind a public crate type, many behaviours, no new dependency, no protocol change).
Go stays the oracle and `pen/**` is untouched.

## Baseline & Audit Evidence

Baseline `goat2` at `63f13bd1` (2026-12-18), after P3-0 (#6333).

- Read (inferred from code) `relayserver.go` (2,180 lines), `outq.go` (711), `listen.go` (76), `mempressure.go:61-63`,
  and the helpers the core calls on every path (`ws_ticket.go:143-186,425-442`, `entitlement.go:50-71,822-832`,
  `revocation.go:985-1019`, `authrefresh.go:38-40`, `observe.go:11`, `push_http.go:131-136`,
  `accountroom.go:141-150,363-366`) to pin down what each answers while its lane's handle is unset.
- Read coder/websocket v1.8.14 (`accept.go` `verifyClientRequest` and `accept`, `close.go`, `read.go`) for the
  handshake refusals, the 101 answer and the close handshake Go's relay inherits.
- Observed with Go 1.26.0, the toolchain `pen/go.mod` selects: `cap(own(nil, n))` for 15 sizes (0, 1, 4, 5, 7, 32, 33,
  100, 4096, 5000, 32760, 32761, 32768, 65541 and 106496 bytes) gives 0, 8, 8, 8, 8, 32, 48, 112, 4096, 5376, 32768,
  32768, 32768, 73728 and 106496. The queue's costs use these capacities, so the unit test pins them.
- Read tokio-tungstenite 0.28 and tungstenite 0.28. Three facts shaped the reader and the writer. tungstenite reserves
  a frame's declared length before reading it (`protocol/frame/mod.rs:190`). It refuses to send a close frame once
  the peer closed while it still holds its echo of the peer's close (`protocol/mod.rs:500,597-607`). And it treats
  some close codes Go accepts as protocol errors (1014 maps to `Bad`, `protocol/frame/coding.rs:236-257`).
- Read coder/websocket's frame checks (`read.go:182-216,289-366,368-392,455-476`, `close.go:254-293`). On a bad
  reserved bit, an unknown opcode, a control frame over 125 bytes or fragmented, a bad close payload, a stray
  continuation or a new message inside a fragmented one it writes a 1002 close whose reason is the error text
  (`write.go:382-384`). A negative length or an unmasked client frame ends the read with no close frame. A peer's
  valid close is echoed at once, code and reason as received.

## Decisions

All decisions below are this lane's.

- **Files.** Only `src/{transport,budget,room}/**`, `tests/p3a_*` and this entry changed. The P3-0 entry hands the
  crate root to the P3-A integrator, but this lane was asked to stay inside the three folders, so `lib.rs` is
  unchanged. The new public types are reached through their folders (`goat2_pen_relay::transport::{Relay, Wiring,
  CapListener}`). Re-exporting them from the crate root is left to the integration PR. No dependency was added.
- **What the core serves now.** `Relay::new(Config, Wiring)` builds Go's `Server` with every lane handle nil.
  `/healthz`, `/v1/node/<id>` and `/v1/client/<id>` are complete. Every other route gives Go's answer with that route's
  handle or setting unset. The admin endpoints answer 404 (no token), `/v2/ws-ticket` 404 with `no-store` and
  `Vary: Origin`, `/v2/tunnel/` 404, `/v1/push/*` 404 with `no-store`, and an account room 400 `bad account id` or 403
  `relay entitlement verifier not configured`. A token on an uplink gets 403 and on a client the 4401 close Go gives
  without a verifier. `require_entitlement` refuses everyone, as Go's relay does without keys. The two query and
  subprotocol checks Go runs on every client without a verifier (`hasForbiddenAuthQuery`, `parseTunnelSubprotocols`)
  are in `transport/admission.rs`, so a zero-settings relay closes `?token=` clients 4403 as Go does. P3-C's verifier
  replaces this module's verdicts when it is wired in.
- **Settings the core cannot honour yet are refused.** `Relay::new` fails with `Error::Config` for
  `tunnel.enable_v2` (P3-B), an admin or stream token, trusted proxies, metering and quotas (P3-C). Ignoring them would
  silently serve a different relay. The settings that have no effect in Go without their handle (ticket limits,
  revocation store sizes, `traffic_nodes`, `no_auth_refresh`, `jwt_required`) are accepted.
- **One message at a time, charged on Go's schedule.** `transport/ws_io.rs` sits between the connection and
  tokio-tungstenite and follows the frames going by. It hands tungstenite at most one data message at a time, so each
  message starts with the limit its socket has after the previous one was handled (96 bytes until an uplink
  authenticates, then 1 MiB). It charges the large-read pool exactly as `readMessage` grows its buffer (4 KiB, then
  104 KiB, then doubling, with old and new buffer counted while it grows), through `budget::ReadMeter`. A data frame
  that would take its message past the limit never reaches tungstenite, which would reserve its declared length. Its
  bytes are counted here up to the limit plus one, as Go reads them, and the message is refused (4403 before
  authentication, else 1009). Text frames pass on as binary ones, so tungstenite does not reject a text message that
  is not UTF-8. Go does not check it either, and such a text still closes 1003, or 4402 when it starts with `a:`.
- **Queue costs are Go's allocator's.** `budget::go_cap` holds Go 1.26's size classes and 8 KiB pages, so an item's
  cost, the per-session queue share and the budget charges are the same numbers Go computes. `alloc_size`
  (Go's estimate) stays where Go uses it (reservations, the fair-share check, the read buffer steps).
- **Frames and closes as coder/websocket handles them.** The frame scanner in `transport/ws_io.rs` runs
  coder/websocket's checks in its order and with its error texts, before tungstenite sees the frame. A protocol error
  queues the 1002 close with that reason ahead of anything queued (`OutQueue::echo_close`), as coder writes it
  directly. A peer's close never reaches tungstenite either. The relay echoes it the same way (an empty frame for one
  without status, the reason bytes as received, 1014 included) and ends the socket with the peer's code. Close frames
  go out as raw frames so codes and reasons are sent as given. A close sends the frame within 5 s and waits up to 5 s
  for the peer's, all under the write timeout. An abort (Go's `CloseNow`) wins over a queued close that is ready at
  the same moment, so an aborted socket never gets a close frame. A client refused when it joins (4404, 4429) is
  drained until its close, as coder/websocket's close handshake reads.
- **Left for the lanes that own them.** The outbound queue's traffic tallies (`track`, `endSession`, item marks) belong
  to the traffic log (P3-C), as do entitlement expiry, in-band renewal, tenant checks, the meter and quotas in the room.
  Tunnel streams in the room are P3-B's. Each folder's doc names what its lane adds.
- **Go parity is tested against the Go binary.** `tests/p3a_go_parity.rs` builds `goat2-pen` from `pen/` (as
  `goat2-pen-cli`'s oracle tests do, and CI's Rust test shards install Go from `pen/go.mod`), runs `relay serve --plain`
  with the same caps as the Rust relay, and requires identical transcripts. A relay started that way caps connections
  at accept (`listen.go`), so a socket past `--max-sockets` is closed before any HTTP answer, by both relays. The
  ServeHTTP 429 path is covered by `tests/p3a_relay.rs` without the listener, as Go's own test serves it.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/p3-a-relay-core` | P3-A lane | `goat2-pen-relay` `src/{transport,budget,room}`, `tests/p3a_*`, this entry | see PR (2026-12-18) |

## Verification Proofs

On `feat/p3-a-relay-core` over `63f13bd1`, on Linux x86_64. The PR carries the exact head.

- `cargo test --locked -p goat2-pen-relay` -> exit 0. Lib 52 passed (P3-0's 17 and 35 new ones: Go size classes and
  `allocSize`, budget totals and shares, the read schedule for a 1 MiB limit step by step, the full-pool and over-budget
  reads, the queue's pong cap, overflow abort, close timer, reservations and write timeout, the frame scanner, source
  keys, the listener's caps, Go's `%q`, path and query decoding, the no-verifier admission, the unwired-setting
  refusals). `tests/p3a_go_parity.rs` 12 passed. `tests/p3a_relay.rs` 13 passed. 0 failed, 0 ignored.
- Go parity (`p3a_go_parity`), each the same transcript from both relays. 27 HTTP answers byte for byte (status,
  `content-type`, `cache-control`, `vary`, `nosniff`, `sec-websocket-version` and `-accept`, body), including every
  coder/websocket handshake refusal. Sessions both ways with close codes 4000 and 4097, bad answers 4403, offline 4404,
  replacement 4409 with no reused sid, pending and active caps 4429, frame types and ACKs 4402, non-UTF-8 text 1003 and
  4402, exactly 4 MiB to a silent client then 4408, 1 MiB forwarded and 1 MiB + 1 closing 1009, ping and pong, 1003,
  the first-message rule 4408, a low-order Noise ephemeral 1008, a close without status reaching the node as 1005,
  the heavy-session fair share (bounded by 4 MiB - 16 KiB + 7 bytes, as Go's test bounds it), the empty-frame flood,
  the listener caps, squatter eviction 4429, the client refusals 4403 `query auth forbidden` and 4401 `relay
  entitlement verifier not configured`, and 15 malformed frames on a fresh uplink (reserved bits on a data frame and a
  ping, unmasked, unknown data and control opcodes, a 126-byte ping, a fragmented ping, close payloads of one byte and
  with codes 999 and 1005, closes with 1014, without status and with a reason that is not UTF-8, a stray continuation,
  a new message inside a fragmented one).
- Fail first. Against the P3-0 source (`git checkout 63f13bd1 -- crates/goat2-pen-relay/src`) both test targets fail
  to compile (`unresolved imports goat2_pen_relay::transport::Relay, goat2_pen_relay::transport::Wiring`, `cannot
  find type CapListener`). Before the relay echoed a peer's close, `p3a_sessions_carry_data_both_ways_and_close_codes`
  failed (the Rust client saw -1 where Go's saw 4000). Before the frame checks, the malformed-frame scenario failed
  (Go answered a reserved bit with 1002 `received header with unexpected rsv bits set: true:false:false`, the Rust
  relay with 4404). Before the abort took priority over a ready close,
  `p3a_drop_uplink_close_and_online` failed in one full run (4404 where -1 was expected), and 20 repeated runs pass after.
- Mutations, each reverted. `heavy_fair_share` that never shrinks fails
  `heavy_fair_share_clamps_at_light_session_without_underflow`. Queue costs by `allocSize` fail
  `charges_follow_go_s_size_classes_and_return_once_written`. Without the echo, two parity tests fail (run on the first
  version of the echo, a flush of tungstenite's queued reply).
- `cargo clippy --locked -p goat2-pen-relay --all-targets -- -D warnings` -> exit 0. `cargo fmt --all --check` -> exit 0.
- `python3 scripts/check-layers.py --manifests` and `cargo metadata --format-version 1 --no-deps --locked | python3
  scripts/check-layers.py` -> `check-layers: ok, 74 crates, 0 without a layer, 0 layer violations` (both).
- `pnpm check:ratchets` -> exit 0, `rust-file-lines-over-1000` 133 / 134 (largest new file `room/state.rs`, 901 lines).
  `node scripts/check-discipline.ts` -> `discipline: 0 finding(s)`. `git diff --check` -> clean.
- `git diff 63f13bd1 -- Cargo.lock Cargo.toml crates/goat2-pen-relay/Cargo.toml` -> empty.

NOT RUN: Windows and macOS builds. NOT RUN: `ci:rust-test`, `ci:rust-full` and the hand-run `Windows Pen tests` job
(labels and dispatch are the coordinator's call). NOT RUN: G3 and P3-E's load harness (they need `relay serve` from
P3-D).

## Open Gaps

1. Wiring. P3-B's tunnel, P3-C's verifiers, revocation store, owner slots, tickets, trusted proxies, meter, quotas and
   traffic log, and P3-D's account rooms, push and memory-pressure check plug into `Relay::new` and the room. Until
   then the refusals above keep a misconfigured relay from starting. Next step is the integration PR after B, C and D
   land.
2. Crate-root re-exports of `Relay`, `Wiring` and `CapListener` wait for that PR, since this lane did not touch
   `lib.rs`.
3. Memory. The read charges match Go's, but tungstenite also keeps its own copy of a message while it assembles it,
   so the process holds up to about twice what the large-read pool counts for messages in flight. The caps still
   bound it.
4. Hooks for refused messages. `Hooks::on_read` for a message past its limit reports its first five bytes (Go has
   the whole 97 bytes or 1 MiB + 1 read). Kind and length match Go's.

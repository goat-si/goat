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
- Read coder/websocket v1.8.14, which Go's relay runs on. `accept.go` (`verifyClientRequest`, `accept`) gives the
  handshake refusals and the 101 answer. `read.go:183-218,289-366,368-392,456-476`, `close.go:254-293` and
  `write.go:231-327,382-384` give the frame checks, the control frames, the close state and the close handshake.
- Observed with Go 1.26.0, the toolchain `pen/go.mod` selects. `cap(own(nil, n))` for 15 sizes (0, 1, 4, 5, 7, 32, 33,
  100, 4096, 5000, 32760, 32761, 32768, 65541 and 106496 bytes) gives 0, 8, 8, 8, 8, 32, 48, 112, 4096, 5376, 32768,
  32768, 32768, 73728 and 106496. The queue's costs use these capacities, so the unit test pins them.
- Read tokio-tungstenite 0.28 and tungstenite 0.28, which the first two commits used for the socket. tungstenite
  reserves a frame's declared length before its payload arrives (`protocol/frame/mod.rs:190`), buffers automatic pongs
  without a bound (`protocol/mod.rs:457-464,555-569`), refuses a close frame once the peer closed
  (`protocol/mod.rs:500,597-607`) and rewrites close codes Go accepts (1014, `protocol/frame/coding.rs:236-257`).
  Review round 1 showed the first two break the relay's memory bounds, so the relay now frames the WebSocket itself.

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
- **The relay frames the WebSocket after the upgrade** (`transport/ws_io.rs`), as coder/websocket does for Go's
  relay. The handshake stays coder's (`transport/http.rs`, with tungstenite's `derive_accept_key`).
  - `WsReader` reads one message at a time into a buffer that grows on `readMessage`'s schedule (4 KiB, then
    104 KiB, then doubling up to the limit plus one byte, the old and the new buffer both counted while it grows),
    and charges the large-read pool for each step before it allocates it (`budget::ReadMeter`). That buffer is the only
    copy of the message, so what the pool counts is what the relay holds. While the buffer grows the old and the new
    buffer stay charged until the new one is allocated, and a read that ends early (cancelled included) gives its charge
    back through a guard. A message past its limit (96 bytes before an
    uplink authenticates, else 1 MiB) is read up to the limit plus one byte and handed to the room as Go reads it, and
    its charge goes back once it is handled.
  - Each frame gets coder's checks in its order and with its error texts. A protocol error writes a 1002 close with
    that reason. A negative length or an unmasked frame ends the read without a close.
  - Control frames are handled while reading, as coder does. A ping is answered by the reader with a pong written
    under the write lock, so pongs never pile up. One 5 s deadline covers a control payload and its reply. A reply that
    misses it while waiting for the write lock fails alone (the frame being written keeps its own time), and one that
    misses it while its bytes go out ends the connection, so a frame left half written is never followed by another. A peer's close is echoed with its
    code and reason bytes (an empty frame for one without status, 1014 included) and closes the connection. Nothing is
    read from an aborted connection, bytes already buffered included.
  - `WsConn` keeps coder's close state. No frame goes out after a close frame, and a close both sent and received
    closes the connection. `close_handshake` (coder's `Close`) writes the close within 5 s and waits up to 5 s for the
    reader. After the room stops the socket or after a refusal, the reader reads nothing until this side's close frame
    went out, then drains until the peer's close, as Go's relay reads nothing after `readLoop` until `Close` wrote its
    frame and `waitCloseHandshake` drains. A socket refused at the upgrade (a 4401 or 4403 reason, `busy`) gets its close
    first and is drained for at most 5 s after.
  - An abort (Go's `CloseNow`) wins over a queued close that is ready at the same moment, so an aborted socket never
    gets a close frame. Text is not checked for UTF-8, as in Go.
- **Queue costs are Go's allocator's.** `budget::go_cap` holds Go 1.26's size classes and 8 KiB pages, so an item's
  cost, the per-session queue share and the budget charges are the same numbers Go computes. `alloc_size`
  (Go's estimate) stays where Go uses it (reservations, the fair-share check, the read buffer steps). A queued item is
  24 bytes, so `itemOverhead` (128) still pays for four ring slots, and the ring halves at a quarter full as Go's does.
- **A socket joins its room before its room is published.** The server counts the socket in its node's room, the
  room takes it as a member, and only then is `k.room` set and the eviction mark read, both under the server lock as Go
  sets them. A newer uplink that evicts it before that finds no room and only marks it. One after that reaches it in
  its room. The server lock is still only ever taken inside a room lock, never the reverse.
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

On `feat/p3-a-relay-core` over `63f13bd1`, on Linux x86_64. Code as of `89b23e2c`. The last commit only moves `transport/ws_io.rs`'s unit tests into
`transport/ws_io_tests.rs` (the repository's `*_tests.rs` convention), so no production file of this lane passes 1000
lines. The PR carries the exact head.

- `cargo test --locked -p goat2-pen-relay` -> exit 0. Lib 67 passed (P3-0's 17 and 50 new ones: Go size classes and
  `allocSize`, budget totals and shares, the read schedule for a 1 MiB limit step by step, the full-pool and over-budget
  reads, the queue's pong cap, overflow abort, close timer, reservations, write timeout, slot size and ring shrink,
  the WebSocket reader over an in-memory connection (fragments with a ping inside, the charged buffer, a declared
  1 MiB frame holding only the charged 208 KiB buffer, the 97-byte pre-auth read, the over-budget refusal, the close
  echo, nine protocol errors with coder's texts, frames dropped without a close, the close handshake, a refusal and a
  drain that a buffered peer close cannot pre-empt, a stalled control payload and a stuck pong ending the connection
  at their deadline, a pong that cannot get the write lock failing alone, no read after an abort, a cancelled read giving its charge back), the charge held while the
  buffer grows, close payloads
  and names, source keys, the listener's caps, Go's `%q`, path and query decoding, the no-verifier admission, the
  unwired-setting refusals, the eviction while an uplink joins its room). `tests/p3a_go_parity.rs` 12 passed.
  `tests/p3a_relay.rs` 13 passed. 0 failed, 0 ignored.
- Go parity (`p3a_go_parity`), each the same transcript from both relays. 28 HTTP answers byte for byte (status,
  `content-type`, `cache-control`, `vary`, `nosniff`, `sec-websocket-version` and `-accept`, body), including every
  coder/websocket handshake refusal and a key with nonzero trailing bits. Sessions both ways with close codes 4000 and
  4097, bad answers 4403, offline 4404, replacement 4409 with no reused sid, pending and active caps 4429, frame types
  and ACKs 4402, non-UTF-8 text 1003 and 4402, exactly 4 MiB to a silent client then 4408, 1 MiB forwarded and
  1 MiB + 1 closing 1009, ping and pong, 1003, the first-message rule 4408, a low-order Noise ephemeral 1008, a close
  without status reaching the node as 1005, the heavy-session fair share (bounded by 4 MiB - 16 KiB + 7 bytes, as Go's
  test bounds it), an answered session flooding empty frames toward a node that stopped reading (several of them reach
  the node, then that session ends 4408 and the uplink stays), the listener caps, squatter eviction 4429, the client refusals 4403 `query auth
  forbidden` and 4401 `relay entitlement verifier not configured`, and 16 frame cases on a fresh uplink (reserved bits
  on a data frame and a ping, unmasked, unknown data and control opcodes, a 126-byte ping, a fragmented ping, close
  payloads of one byte and with codes 999 and 1005, closes with 1014, without status and with a reason that is not
  UTF-8, a stray continuation, a new message inside a fragmented one, a ping and a close in one packet).
- Fail first. Against the P3-0 source (`git checkout 63f13bd1 -- crates/goat2-pen-relay/src`) both test targets fail
  to compile (`unresolved imports goat2_pen_relay::transport::Relay, goat2_pen_relay::transport::Wiring`, `cannot
  find type CapListener`). Before the relay echoed a peer's close, `p3a_sessions_carry_data_both_ways_and_close_codes`
  failed (the Rust client saw -1 where Go's saw 4000). Before the frame checks, the malformed-frame scenario failed
  (Go answered a reserved bit with 1002 `received header with unexpected rsv bits set: true:false:false`, the Rust
  relay with 4404). Before the abort took priority over a ready close, `p3a_drop_uplink_close_and_online` failed in one
  full run (4404 where -1 was expected), and 20 repeated runs pass after.
- Mutations, each reverted. No abort check before buffered reads fails `buffered_frames_are_not_read_after_an_abort`.
  Dropping the growth charge before the allocation fails `the_old_and_new_buffer_stay_charged_while_the_buffer_grows`.
  Draining without waiting for this side's close fails `the_drain_waits_for_this_side_s_close_frame`. A refusal that
  drains before its close fails `a_refusal_is_written_before_a_close_the_peer_already_sent`. Ending the connection
  when a pong only waited for the write lock fails `a_pong_that_cannot_get_the_write_lock_fails_alone`. `heavy_fair_share` that
  never shrinks fails
  `heavy_fair_share_clamps_at_light_session_without_underflow`. Queue costs by `allocSize` fail
  `charges_follow_go_s_size_classes_and_return_once_written`. Without the close echo (run on the first version of the
  echo) two parity tests fail.
- Load. 50 runs of the three test binaries with `RUST_TEST_THREADS=4` and a busy loop on each of the 4 cores, as
  AGENTS.md asks for timing-bound tests. On `a69433d5` 49 of 50 passed. The failure was a byte count that depends on
  timing in both relays (now Go's bound). On `ca549a9a`, `6d6352fc`, `01c3bbad` and `89b23e2c` 50 of 50 passed. One run started on `bfe67553` executed a
  unit-test binary still built from a mutation and failed that mutation's test 50 times. It is not counted, and the
  `89b23e2c` run rebuilt from the clean tree first.
- `cargo clippy --locked -p goat2-pen-relay --all-targets -- -D warnings` -> exit 0. `cargo fmt --all --check` -> exit 0.
- `python3 scripts/check-layers.py --manifests` and `cargo metadata --format-version 1 --no-deps --locked | python3
  scripts/check-layers.py` -> `check-layers: ok, 74 crates, 0 without a layer, 0 layer violations` (both).
- `pnpm check:ratchets` -> exit 0, `rust-file-lines-over-1000` 133 / 134 (largest new production file
  `room/state.rs`, 901 lines).
  `node scripts/check-discipline.ts` -> `discipline: 0 finding(s)`. `git diff --check` -> clean.
- `git diff 63f13bd1 -- Cargo.lock Cargo.toml crates/goat2-pen-relay/Cargo.toml` -> empty.

NOT RUN: Windows and macOS builds. NOT RUN: `ci:rust-test`, `ci:rust-full` and the hand-run `Windows Pen tests` job
(labels and dispatch are the coordinator's call). NOT RUN: G3 and P3-E's load harness (they need `relay serve` from
P3-D).

## Review

Round 1, Codex `gpt-6.3-astra` (high, default tier), read-only, on `ca549a9a`. REQUEST CHANGES with 2 P0, 5 P1 and
3 P2. All are fixed in `6d6352fc`.

- P0. tungstenite reserved an in-limit frame's declared length (up to 1 MiB) before its payload was charged, and
  buffered automatic pongs without a bound. Fixed by the relay's own framing (above). A unit test shows a declared
  1 MiB frame with 200 KiB arrived holds the 208 KiB buffer, charged.
- P1. A control frame could stall behind a small output buffer, a ping coalesced with a close was lost, and header-only
  errors waited for the payload. Fixed by the same reader (a parity case sends a ping and a close in one packet).
- P1. An eviction between the server join and the room join could be lost. Fixed by the join order above, with a
  unit test that drives that interleaving. The first version read the mark before the room held the socket (inferred
  from the code, not run against it).
- P1. A refused read ended the reader, so the close handshake did not drain and the read charge waited for teardown.
  The reader now drains until the peer's close, and charges go back right after the message is handled.
- P1. The queue's ring kept its peak capacity and a slot was larger than Go's overhead pays for. Fixed (24-byte slots,
  the ring halves at a quarter full), with unit tests.
- P2. The empty-frame test ended under the pending rule before any queue pressure. It now answers the session and
  pauses the node's reads. Key decoding now accepts trailing bits as Go's does. The Go oracle's start is bounded and its
  child is owned from spawn.

Round 2, same reviewer, on `6d6352fc`. Both P0s and the round-1 findings confirmed fixed except two partial ones.
REQUEST CHANGES with 4 P1 and 2 P2, all fixed in `01c3bbad`.

- P1. The growth charge dropped to the new buffer before the Vec grew. It now holds both through the allocation.
- P1. A buffered peer close could be echoed before the relay's own refusal close. The reader now drains only after
  this side's close went out, and a refusal at the upgrade writes its close before draining.
- P1. A control timeout left the connection writable after a partial frame, and the pong got a fresh 5 s. One deadline
  now covers both, and missing it ends the connection.
- P1. Frames already buffered could still be read after an abort. Reads now check the abort first.
- P2. A cancelled read could strand its charge (now a guard). The flood test counted attempted sends (now the frames
  the node received).

Round 3, same reviewer, on `01c3bbad`. All six round-2 fixes confirmed. REQUEST CHANGES with 1 P1, fixed in
`bfe67553`.

- P1. A pong that timed out waiting for the write lock aborted the connection under a DATA write still in its own
  time. coder/websocket fails such a frame before arming any I/O deadline (`write.go:243-248`). The wait for the lock
  and the write now time out apart, and only the second ends the connection.

Round 4, same reviewer, on `bfe67553`. APPROVE, 0 P0 and 0 P1, with a P2 and a P3 that `89b23e2c` also fixes.

- P2. After a failed read (a pong that lost its turn at the write lock) the reader ended at once, so this side's
  close did not wait for the peer's. It now drains after this side's close like the other refusals, and a dead or
  aborted connection still ends that drain at once.
- P3. The contention test now waits until the DATA write holds the write lock instead of yielding once.

## Open Gaps

1. Wiring. P3-B's tunnel, P3-C's verifiers, revocation store, owner slots, tickets, trusted proxies, meter, quotas and
   traffic log, and P3-D's account rooms, push and memory-pressure check plug into `Relay::new` and the room. Until
   then the refusals above keep a misconfigured relay from starting. Next step is the integration PR after B, C and D
   land.
2. Crate-root re-exports of `Relay`, `Wiring` and `CapListener` wait for that PR, since this lane did not touch
   `lib.rs`.
3. `tokio-tungstenite` stays a dependency of the crate for `derive_accept_key` and the tests' WebSocket client. The
   manifest is the integrator's, so this lane did not trim it.

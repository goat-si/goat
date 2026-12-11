# Part 9 P9-1: mobile transport core, SchemaBinary negotiation and fallback

## Goal

Phase 1 of the Part 9 transport work: a pure Rust transport core (QUIC with TLS 1.3, SchemaBinary
frames, the S2 credit window, the QUIC-to-WebSocket fallback), fail-closed SchemaBinary negotiation on
host WebSocket connections, and the matching Go Pen socket, mobile TypeScript and Rust bridge pieces.
Done for this slice: every piece built and tested, the host side behind an off-by-default switch, and
nothing changed for clients that never negotiate.

## Baseline & Audit Evidence

- Baseline `origin/goat2` at `4e12fc3dc1` (2026-12-11).
- Observed: `crates/goat2-host-ws/src/ws/connection.rs` ignored binary frames (`_ => {}`); the Go Pen
  socket already refused binary with 1003 (`apps/mobile/modules/goat-pen/go/socket.go`, RecvText);
  `apps/mobile/src/connection/penSocket.ts` turned bytes into text.
- Observed: `quinn` 0.11, `rustls` 0.23 (ring) and `zstd` 0.13 were already in `Cargo.lock`; the new
  crate adds no external package (`git diff Cargo.lock` shows only the two new workspace packages).

## Decisions

- SchemaBinary v1 payload is the UTF-8 JSON text of one protocol frame, so binary frames run through
  the same validation as text frames. The header carries a decoded and a wire length; both are checked
  before any payload byte or zstd decoding; a whole frame fits one 8 MiB WebSocket message.
- Binary needs both `codec/schema-binary-v1` and `flow/credit-window-v1`; zstd and QUIC need the codec.
- S2 frames are at most half the 256 KiB window and the receiver acknowledges every 4 frames or half a
  window, which rules out a window deadlock; the host takes terminal frames only while a whole S2
  frame fits, and control frames stay on the text path.
- The host answers the negotiation directly on the socket (ahead of queued frames), and the Go socket
  applies the grant inside its read loop, so no binary frame can arrive before the client allows it.
- QUIC: the host certificate is pinned by SHA-256, TLS 1.3 only; the client sends only idempotent
  frames as 0-RTT data, and the host reads streams only after the full handshake.
- Review round 1 (P1): no shipped client offers SchemaBinary and no host serves QUIC; wiring the Expo
  module exports and a host QUIC listener is outside this slice's owned paths. Decision: the host grant
  is behind `WsOptions::schema_binary` (`GOAT2_SCHEMA_BINARY=1`), off by default.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_feat-part9-p1-quic-binary-transport` | P9-1 lane | this slice | see the PR head (2026-12-11) |

## Verification Proofs

- `cargo test -p goat2-mobile-transport`: 15 unit and 4 QUIC loopback tests pass (pinned TLS 1.3 and
  priority streams, 0-RTT idempotent only, `rebind` migration, wrong pin and silent UDP fall back).
- `cargo test -p goat2-host-ws`: the full suite passes; `ws::transport_tests` failed 3/3 against the
  baseline `connection.rs` and pass with the change (RED first).
- `cargo test -p goat2-pen-rs`: 4 pass. `cargo clippy -D warnings` and `cargo fmt --check` clean.
- `go test ./...` in `apps/mobile/modules/goat-pen/go`: pass, with the SchemaBinary tests.
- `pnpm exec vp test run --project unit src/connection/` in `apps/mobile`: 32 files pass.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `python3 scripts/check-layers.py --manifests`,
  `node scripts/check-discipline.ts origin/goat2 HEAD`: pass.
- NOT RUN: simulator or device run (no production client negotiates yet), full CI, Windows/macOS runs.

## Open Gaps

1. Expo module exports `offerSchemaBinary` / `sendSchemaBinary` (Swift and Kotlin over the Go socket)
   so a shipped phone offers SchemaBinary; then turn the host switch on.
2. A host QUIC listener (host-core) with the certificate pin delivered at pairing, and the phone's use of
   `connect_with_fallback` with `ReliableOutbox`/`Dedup` over a live session.
3. The UniFFI binding for `apps/mobile/modules/goat-pen-rs` (new dependency, needs approval).

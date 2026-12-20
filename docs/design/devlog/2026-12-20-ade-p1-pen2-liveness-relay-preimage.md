# Devlog: Pen 2 LivenessClock + TCP RST Teardown & Stateless `rt-*` Relay Route Preimage Auth

- **Date:** 2026-12-20
- **Branch:** `feat/ade-pen2-liveness-clock-and-relay-preimage`
- **Base SHA:** `a83b2e181117288789f6011d8406360c98ea633a`
- **Work Class:** C4 (Core Networking Liveness Contract + Relay Authentication & Ownership Security)

## Summary

Implemented two Pen 2 networking & relay reliability/security upgrades across both Go (`pen/`) and Rust (`crates/goat2-pen-*`) with full cross-language parity and backward compatibility:

1. **Pen 2 Direct-Link `LivenessClock` & TCP `RST` Teardown**
   - Replaced the 25 s blackhole window (`DirectPingInterval=15s` + `DirectPongTimeout=10s`) with a deterministic `LivenessClock` anchored on the **first unanswered RFC 6455 Ping probe** (`DirectPingInterval=1s`, `DirectPongTimeout=3s`, `DirectLivenessTick=500ms`, `DirectLivenessStallThreshold=1s`), detecting dead direct links in **3–4 s**.
   - **Local-stall exemption:** Any tick whose monotonic delta `>= 1 s` (GC pause, VM pause, scheduler stall) or forward wall-clock delta `>= 1 s` (macOS sleep where monotonic pauses while wall time jumps) is exempted and does not advance the unanswered-probe counter; backward wall-clock steps (NTP) do not suppress liveness detection.
   - **TCP `RST` teardown:** On confirmed dead-link cutoff (`4408` `CodeTimeout`), both Go (`SetLinger(0)` via `directTCP.SetLinger` + `abortConnRST`) and Rust (`CountedTcp::drop` via `socket2::SockRef::set_linger(Some(Duration::ZERO))`) immediately abort the underlying TCP connection with `SO_LINGER(on=1, linger=0)` so peer and proxy sockets tear down without lingering half-open state. Graceful `Close()` continues to send a WebSocket close frame + TCP `FIN`.
   - **Backward compatibility:** Zero wire-protocol changes (standard RFC 6455 Ping/Pong control frames, matching payload only).

2. **Stateless `rt-*` Publisher Route Preimage Verification**
   - Added additive constant-time stateless route preimage verification (`X-GOAT-Route-Token: rt-<16..=256 URL-safe chars>`) hashed with domain-separated SHA-256 (`"goat2-pen-relay-route-token-v1\0" || token_bytes`) and compared in constant time (`crypto/subtle.ConstantTimeCompare` / `subtle::ConstantTimeEq`). Raw preimages are never stored in relay memory—only the 32-byte digest.
   - **Three-stage enforcement before acquiring/evicting live ownership:**
     - **Stage 1 (Pre-upgrade HTTP, `/v1/node/<nodeId>` only, after entitlement/Upgrade/JWT checks and before `reserve()`):** Rejects duplicate headers (multi-header smuggling), malformed tokens, missing tokens under `RequireRouteToken`, entitlement `routeTokenHash` mismatches, and mismatches against a live publisher's bound digest with HTTP `403` without touching the live daemon or unauth queue.
     - **Stage 2 (Atomic under room lock in `authenticate()` before `dropUplink`):** Closes concurrent handshake-window TOCTOU races by verifying the candidate's bound digest against `rm.uplink`'s bound digest in constant time and closing mismatched candidates `4403` (`CodeRelayAuth`) without evicting the active daemon.
     - **Stage 3 (In-band entitlement renewal `auth:<seq>:<tok>`):** Prevents an unbound uplink from adopting an unverified `routeTokenHash` and prevents a bound uplink from swapping or stripping `routeTokenHash` on renewal.
   - **Rollout compatibility:** Default `RequireRouteToken = false` keeps legacy publishers and all `/v1/client/` + `/v2/tunnel/` paths working unchanged; upgrading from a legacy publisher to an `rt-*` publisher succeeds cleanly.

## 4-Layer Vertical Wiring Table

| Layer | Item 1: `LivenessClock` & TCP `RST` | Item 2: Stateless `rt-*` Route Preimage Auth |
|---|---|---|
| **1. Protocol & Constants** | `pen/internal/relay/direct.go`, `crates/goat2-pen-net/src/limits.rs`, `pen/conformance-vectors/host/net_test.go`, `pen/conformance-vectors/host/net-constants.json` | `pen/internal/relayserver/route_auth.go`, `pen/internal/relayserver/entitlement.go`, `crates/goat2-pen-relay/src/policy/route_auth.rs`, `crates/goat2-pen-relay/src/policy/entitlement.rs`, `crates/goat2-pen-relay/src/policy/verifier.rs` |
| **2. Core State Machine / Policy** | `pen/internal/relay/liveness.go`, `crates/goat2-pen-net/src/liveness.rs` | `pen/internal/relayserver/route_auth.go`, `pen/internal/relayserver/authrefresh.go`, `crates/goat2-pen-relay/src/policy/route_auth.rs`, `crates/goat2-pen-relay/src/policy/admission.rs`, `crates/goat2-pen-relay/src/policy/mod.rs` |
| **3. Transport & Socket Lifecycle** | `pen/internal/relay/direct.go` (`directTCP.SetLinger`, `directConn.pinger`, `abortDead`, `cutRST`), `crates/goat2-pen-net/src/direct.rs` (`CountedTcp::drop` RST), `crates/goat2-pen-net/src/direct/session.rs` (`DirectConn::pinger`, `abort_dead`) | `pen/internal/relayserver/relayserver.go` (`ServeHTTP`, `sock`, `room.authenticate`), `crates/goat2-pen-relay/src/room/sock.rs`, `crates/goat2-pen-relay/src/room/forward.rs`, `crates/goat2-pen-relay/src/room/policy_ops.rs`, `crates/goat2-pen-relay/src/transport/server.rs`, `crates/goat2-pen-relay/src/transport/dispatch.rs` |
| **4. Deterministic Verification** | `pen/internal/relay/liveness_test.go`, `pen/internal/relay/direct_keepalive_test.go`, `crates/goat2-pen-net/src/liveness.rs`, `crates/goat2-pen-net/tests/direct_liveness_rst.rs`, `crates/goat2-pen-net/tests/net_timers.rs` | `pen/internal/relayserver/route_auth_test.go`, `crates/goat2-pen-relay/src/policy/route_auth.rs`, `crates/goat2-pen-relay/tests/route_preimage_auth.rs` |

## A-Gate Review Refinements Applied

An independent `antigravity/gemini-4-neon` (high reasoning) A-Gate review surfaced 4 P1 design hazards before coding, all folded into the build:
1. **Graceful `Close` vs 1 s `DirectPingInterval`:** Added `pingStop` in Go (`stopTimers`) and `self.timers.cancelled()` exit in Rust `DirectConn::pinger` so graceful closes never fire a ping or stall `DirectCloseWait` (2 s).
2. **Go `coder/websocket` FIN-vs-RST race & Rust awaited `cut()`:** Go `abortDead()` emits `SetLinger(0)` + `Close()` *before* cancelling `pingCtx` and drains the ping goroutine; Rust `abort_dead()` awaits `self.writer.cut().await` directly inside `pinger` after stamping `4408` and arming `abort_rst`.
3. **Send-buffer-full liveness & single in-flight probe:** Rust anchors `LivenessClock::on_probe_sent` *before* writing Ping and runs a single pinned probe future concurrently with the tick loop so a wedged send buffer cannot stall dead-link detection.
4. **Node-only Stage 1 ordering, duplicate-header rejection & Stage 3 renewal bypass:** Placed Stage 1 exclusively on `/v1/node/<nodeId>` after entitlement/Upgrade/JWT checks and before `reserve()`, rejected duplicate/whitespace-padded `X-GOAT-Route-Token` headers, pinned a cross-language golden SHA-256 vector (`c3ed7bead30021651257863bdba4f17e546f840cbcadfe64c2edbd77b844e72e`), and blocked unbound uplinks from adopting or bound uplinks from stripping `routeTokenHash` via in-band renewal.

## C-Gate Review Fixes Applied

An independent `antigravity/gemini-4-neon` (high reasoning) C-Gate review found 1 P0 and 1 P1 bug in Item 1's direct-link `pinger` teardown paths, both fixed with regression tests:
1. **P0 — Rust `DirectConn::pinger()` self-deadlock under backpressured TCP send buffer:** Scoped `tokio::pin!(probe)` inside a block returning `ProbeOutcome` so `probe` (and any `WsWriter::sink` mutex guard held by a stalled `writer.send(Ping)`) is dropped *before* calling `self.abort_dead(close_code::TIMEOUT).await` -> `writer.cut().await`. Verified with `direct_liveness_stalled_send_buffer_does_not_deadlock_and_aborts_with_rst`.
2. **P1 — Peer graceful `Close` during in-flight Ping race (Go & Rust):** Both Go (`isPingConnClosed` + `<-c.done`) and Rust (`self.done.cancelled()` + deferring write errors to `read_loop` while `LivenessClock` bounds any wedged socket) preserve unread buffered frames and the peer's true close code (`1000`) instead of overwriting with `4408` + TCP `RST`. Verified with `TestDirectLivenessPeerGracefulCloseDuringInFlightPingPreservesDataAndCode` and `direct_liveness_peer_graceful_close_during_in_flight_ping_preserves_data_and_code`.

## Verification

- `cargo fmt --check` — pass
- `cargo clippy --locked -p goat2-pen-net -p goat2-pen-relay --all-targets -- -D warnings` — pass (0 warnings)
- `cargo test --locked -p goat2-pen-net --lib liveness` — 3 passed
- `cargo test --locked -p goat2-pen-net --lib limits` — 3 passed (all Go `path:line` citations match)
- `cargo test --locked -p goat2-pen-net --test net_conformance every_exported_go_constant_is_in_the_table_with_go_s_value` — 1 passed
- `cargo test --locked -p goat2-pen-net --test direct_liveness_rst` — 4 passed (stall exemption, 3–4 s cutoff, `ConnectionReset` TCP RST, RFC 6455 peer compat, backpressured send-buffer RST without deadlock, graceful Close during in-flight Ping)
- `cargo test --locked -p goat2-pen-net --test net_timers direct` — 6 passed
- `cargo test --locked -p goat2-pen-relay --lib route_auth` — 2 passed
- `cargo test --locked -p goat2-pen-relay --lib transport::server::tests` — 7 passed
- `cargo test --locked -p goat2-pen-relay --test route_preimage_auth` — 4 passed
- `cargo test --locked -p goat2-pen-relay --test p3c_admission` — 7 passed
- `cd pen && go test -count=1 -race ./internal/relay -run 'TestLivenessClock|TestDirectLiveness|TestDirectKeepalive'` — pass
- `cd pen && go test -count=1 -race ./internal/relayserver -run 'TestRouteToken|TestRoutePreimage|TestAuthRefresh'` — pass
- `cd pen && go test -count=1 ./conformance-vectors/host -run TestNet` — pass
- `pnpm check:ratchets` — pass (0 ratchet ceiling raises; `room/state.rs` unchanged at 982 lines)
- `node scripts/check-discipline.ts origin/goat2 HEAD` — pass (0 findings)

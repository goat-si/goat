# Stage 4: Bilingual Transport Migration — Mobile Pen Client (Go → Rust)

**Status (2027-01-02):** superseded, kept as the plan of record for its date. The node and the relay are Rust too (`crates/goat2-pen-*`), the Go code under `pen/` is gone, and the React Native app (`apps/mobile`) with its `go`/`rust` switch was replaced by `apps/mobile-ios` and `apps/mobile-android`.

**Status:** Phase P Rev 3 (Gate D-1 PASS — 0 P0/P1)
**Baseline:** `origin/goat2` @ `f9f9aaaad904edd0e6a557cadf46bc2fb2727ed6` (2026-12-14)
**Class:** C4 (cryptography/Noise/ML-KEM-768, wire protocol contract, FFI boundary + worker runtime, new Rust crypto dependencies, staged rollout switch with auto-rollback)

---

## 1. Strategic Architecture (Bilingual Boundary)

1. **Desktop Daemon & Relay Server stay in Go (`pen/`):**
   - `pen/internal/daemon`, `pen/internal/relayserver`, `pen/internal/cli`, and `pen/internal/mesh` remain in Go. Process-isolated Go is the authoritative server and daemon runtime.
2. **Mobile-only Pen client migrates into `crates/goat2-client-ffi` (Single Rust Library Invariant):**
   - Phones currently link three runtimes: React Native / Hermes, `gomobile` (`GoatPen`), and Rust (`goat2-client-ffi`, the "megazord" staticlib/cdylib).
   - Stage 4 implements the Rust mobile Pen protocol core inside `crates/goat2-mobile-transport` (Layer 0) and exposes a synchronous-only UniFFI facade inside `crates/goat2-client-ffi/src/pen_transport_ffi.rs` (Layer 1, single library).
   - Frames on the Rust transport flow: `Rust (Pen Noise + PathRace + Stream + WS + negotiated Binary/Z1 hook + ClientCore) → Swift/Kotlin (pure OS/UI shell + NWBrowser/NSD LAN discovery)`.
   - **Zero async UniFFI exports:** Every UniFFI function/method is synchronous (`!swift.contains(" async ")`, `!kotlin.contains("suspend fun")`). `tokio` runs exclusively on a dedicated, lazily constructed internal Rust worker runtime inside `PenTransportManager`.
   - **Native Binary / Z1 Pass-Through & Stage 1 Alignment:** Unlike Go `apps/mobile/modules/goat-pen/go/socket.go:458-461` (`RecvText` refuses non-SchemaBinary binary frames), the Rust mobile WebSocket transport natively carries both UTF-8 text frames and negotiated binary frames (SchemaBinary `GSB1` and `client_ws.zstd/1` `Z1`) with an explicit `InboundBinaryProcessor` trait aligned to Stage 1's locked `goat2_client_ffi::zstd_bridge::{ClientWsZstdMode, OfferedZstd, decode_z1, encode_z1_outbound, looks_like_z1}` signature (`decode_z1(&[u8], mode) -> Result<String, BridgeError>`), while **never** editing `zstd_bridge.rs` in Stage 4 and **never** accepting unnegotiated binary frames on machine sockets (fail-closed `1003`).
3. **Non-Overlap Guardrails:**
   - Do NOT touch `zstd_bridge.rs`, `offerClientWsZstd`, `inner_process.rs` (Stage 1).
   - Do NOT touch `FeedModel.swift`, `FeedModel.kt`, `reducer.ts`, `GoatThreadFeedView.tsx`, `row_batch_ffi.rs` (Stage 2).
   - Do NOT touch `apps/web` or `apps/desktop`.
   - Do NOT restore retired Part 12 flags (`mobile.clientCore`, `mobile.feedThread`, `mobile.feedBot`, `mobile.conversationCache`).

---

## 2. Phase 4A — Shared Go ↔ Rust Golden Protocol Conformance Vectors

Directory: `pen/conformance-vectors/` (schema `pen-conformance/1`), generated and verified by **authoritative Go oracles** and verified identically by **Rust**:
- **Go private-API oracle:** `pen/internal/session/conformance_vectors_test.go` invokes Go's package-private `initiate`, `respond`, `withOffer`, `rekeyOf`, `pqAccept`, `hybridKeys`, and deterministic `hsOpts` (`rng`, `kemSource`, `offerRekey: true/false`) directly against `../../conformance-vectors/01-noise-handshake.json` (plus `-update-conformance` regeneration flag).
- **Go public-API conformance suite:** `pen/conformance-vectors/conformance_test.go` verifies `02-wire-frames.json`, `03-relay-protocol.json`, `04-pathrace-selection.json`, and `05-identity-login.json` against Go's `internal/ident`, `internal/wire`, `internal/stream`, `internal/relay`, `internal/pathrace`, `internal/login`, and `pen/mobile`, plus schema integrity of `01-noise-handshake.json`. Running `cd pen && go test ./...` executes BOTH tests.
- **Rust conformance suite:** `crates/goat2-mobile-transport/tests/pen_conformance_vectors.rs` reads the exact same 5 JSON files from `../../pen/conformance-vectors/` and verifies 100% bit-for-bit equality.

### 2.1 Vector Files & Mandatory Coverage

| File | Authoritative Go Sources | Mandatory Coverage |
|---|---|---|
| `01-noise-handshake.json` | `pen/internal/session` (private oracle), `pen/internal/ident` | 1. **`ik_classical`**: `Noise_IK_25519_ChaChaPoly_BLAKE2s` (kind `0x01`, prologue, static/ephemeral keys, `message1`, `message2`, `handshakeHash`, directional split keys `k_i2r`/`k_r2i`, `keyConfirmation`, `initiatorRecord`, `responderRecord`).<br>2. **`ik_rekey_65536`**: Classical IK with `rekey:65536` offer & echo.<br>3. **`ik_hybrid_mlkem768`**: `Noise_IK` + ML-KEM-768 without `rekey` (legacy parity).<br>4. **`ik_hybrid_rekey_65536` (PRODUCTION MOBILE COMBO)**: `Noise_IK` with BOTH `"pq":"mlkem768"` AND `"rekey":65536`, exact `payload2 = {"v":1,"pq":"...","rekey":65536}\n`, classical KEM record 0 (`1088 + 16 = 1104 B`), hybrid `k_i2r`/`k_r2i`, hybrid `keyConfirmation` record 0, and subsequent hybrid records.<br>5. **`ik_hybrid_classical_fallback`**: Initiator offers PQ+rekey under `PQPrefer`, responder answers classical `{"v":1,"rekey":65536}\n`; accepted under `PQPrefer`, refused `4400` (`PQ_REQUIRED`) under `PQRequire`.<br>6. **`ikpsk2_join` & `ikpsk2_service_pair`**: Full `Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s` (including ephemeral `MixKey` + PSK placement 2, `handshakeHash`, directional split keys, `serviceInviteId`, `servicePsk`, `sas`, `sasText`, 6-digit `pairingCode` + 5 boundary `sasPrefix` cases).<br>7. **`rekey_boundaries`**: Direct Noise `REKEY()` output vector (`ENCRYPT(k, u64::MAX, "", [0;32])[0..32]`), multi-rekey verification at nonces `65536` and `131072` (negotiated `65536`) and `1 << 20` (legacy default) in both directions without resetting nonce.<br>8. **`payload_overflow`**: Exact 2048-byte `maxPayload` cap (`pen/internal/session/session.go:41-42,76-85`, `CONTRACT.md:306`; note: `CONTRACT.md:276`'s older 256-byte line is stale and superseded by the implemented 2048-byte bound) — dropping `rekey` first, then `pq` under `PQPrefer`, and failing `ErrPQRequired` under `PQRequire`.<br>9. **`explained_refusal`**: Verified message 2 `{"v":1,"refused":"unlisted"}\n` and `{"v":1,"refused":"unregistered"}\n` when `"refusal":1` was requested.<br>10. **`negative_cases`**: All 7 libsodium low-order X25519 points, bit-255 set, `>= 2^255-19`, wrong key length, bad kind byte, tampered AEAD tag, unsolicited `pq` acceptance when not offered, unsolicited `rekey:65536` when not offered, malformed/invalid ML-KEM-768 encapsulation key, invalid `rekey` values (`0`, `100`, `-1`), non-empty key confirmation record, cross-channel (`goat2-pen` vs `goat2-dev-pen`) rejection. |
| `02-wire-frames.json` | `pen/internal/wire`, `pen/internal/stream` | 1. **Uplink / v2-tunnel 5-byte mux frames**: `OPEN=1`, `DATA=2`, `CLOSE=3`, `u32 LE` SID, `u16 LE` close code, `MaxMessage = 1 MiB`, plus rejections (short `<5B`, OPEN with payload, CLOSE != 2B, reserved `4..=7`, unknown `0, 8, 255`).<br>2. **Inner Pen stream framing & state machine**: `DATA=0x00`, `FIN=0x01`, `CREDIT=0x02`, `MaxData=65518`, `Window=524288`, `CreditEvery=65536`, all 9 reject cases (`4400` / `4408`), PLUS deterministic state-machine transition vectors for consumed-byte `CREDIT` triggers at 64 KiB, final `CREDIT` on peer `FIN`, half-close (`peerFin` while sender writes; `sentFin` while reader still processes peer `CREDIT`s), simultaneous `FIN`, sender window stall at 512 KiB unblocked by `CREDIT`, and blocked writer backpressure.<br>3. **Channel domain separation**: Release (`goat2-pen`) vs Dev (`goat2-dev-pen`) labels for prologue, invite id, service invite id, join PSK, service PSK, and hybrid HKDF info. |
| `03-relay-protocol.json` | `pen/internal/wire`, `pen/internal/relay`, `pen/internal/session`, `pen/mobile`, `packages/pen-protocol/src/client/pairing.ts` | 1. **Relay origin & WS URL building**: `https/wss`→`wss://` (`:443` stripped), `http/ws`→`ws://` (`:80` stripped), lowercase host, IPv6 brackets, `/v1/client/<nodeId>`, `?channel=control`, `/v2/tunnel/<nodeId>`, invalid scheme/host rejections.<br>2. **Uplink challenge/auth**: `"pen-relay-v1" \|\| origin \|\| nodeId \|\| challenge`, Ed25519 signature, 96B answer.<br>3. **Keepalive, ACK & watchdog rules**: `ping`/`pong`, `a:<total>` valid/invalid parses (`0`, `65536`, `2^53-1` vs empty/negative/leading-zero/float/space/prefix/`2^53`), `AckEvery = 65536` cadence (distinguishing relay-server monotonic/overshoot `4402` enforcement from mobile-client cumulative binary byte accounting including 5-byte mux headers & `CLOSE` frames on v2 tunnels).<br>4. **v2 Tunnel state machine**: `GET /v2/tunnel/<nodeId>` HTTP 404 → v1 `/v1/client/<nodeId>` fallback, non-zero `clientSID` allocation & wrap (`0xFFFFFFFF → 1`), zero/duplicate `OPEN` → `4402`, per-stream isolation (single stream `CLOSE` leaves tunnel & sibling streams intact), stale tunnel eviction on background/network-change.<br>5. **Close codes & timeouts**: Catalog (`1000..4509`), relay refusal remapping (`4401` + non-empty reason → `4403`), `ControlStream` classification, timeouts (`HandshakeTimeout = 10s`, `DialRaceTimeout = 15s`, `PingInterval = 30s`, `InboundSilenceWatchdog = 60s`).<br>6. **Pairing QR v1 & v2 binary payload**: Cross-checked with `packages/pen-protocol/src/client/pairing.ts:306-363` — valid v1 (1–2 relays), valid v2 (0–2 relays + 0–4 private direct addresses with at least one relay or one direct address, including v2 with valid relays and 0 direct addresses as well as relay-free v2 with 1–4 direct addresses), and rejections (all-zero server key, expired beyond skew, public/loopback/link-local/IPv4-mapped direct IP, duplicate direct address, duplicate relay origin, bad version, truncated/trailing bytes). |
| `04-pathrace-selection.json` | `pen/internal/pathrace` | Pure deterministic state-machine transitions matching `pathrace.OpenPathsFallback`: candidate deduplication (`direct` exact URL, `relays`/`fallback` by `RelayKey`), head-start schedule (`DirectHeadStart=100ms`, `PrimaryHeadStart=150ms`, `FallbackHeadStart=250ms`), `RelayWonLast` (`0ms` direct head start when relay won last; restored to `100ms` on direct win or `ForgetNodeRelayWinner`/`ForgetRelayWinners`), relay→direct upgrade, relay-free pairings NEVER dialing fallback relays (fallbacks only raced when an allowlisted saved relay exists), direct unauthenticated `4401`/`4400` ignored while relay `4401`/`4400` aborts race, verified explained refusal (`unlisted`/`unregistered`) aborts on ANY path, `ErrBadMessage2` continues race, direct `Confirm()` failure (`DirectPathError`) triggers relay-only retry when relays exist, cancel-before-confirm aborts pending winner `1000`, cancel-after-confirm closes confirmed session `1000` without recording `RelayWonLast`, failure precedence (`handshakeErr > offline > last`; direct-only → `ErrDirectFailed`). |
| `05-identity-login.json` | `pen/internal/ident`, `pen/internal/login`, `pen/internal/strictjson`, `pen/mobile` | Node identity derivation (`signSeed→signPub→nodeId`, `noisePriv→noisePub→fingerprint`), mobile phone identity derivation (`SHA-256("goat2-pen mobile signing seed v1\0" \|\| noisePriv)` preserving raw unclamped `noisePriv` bytes before X25519 clamping), `ValidNodeID`/`ValidName`/`ValidServiceName`/`ValidAccountID`, login proofs & signatures (`start`, `poll`, `forget`, `register`, `entitlement-refresh`, `delete-account`, `early-access-redeem`, `vouch` with literal `"pen-login/1 mesh-vouch"` prefix, `link-identity`, `apple-signin`), login `kid`, assertion hash, all 13 assertion checks PLUS exact 600s lifetime (`exp - iat == 600`), strict JSON duplicate/unknown/case-variant field rejection, `accountId`/`provider` binding, and legacy empty provider defaulting to `"google"`. |

### 2.2 Rust Crypto Dependencies & Entropy Policy (Layer 0: `crates/goat2-mobile-transport`)

- Pen uses the same record and identity implementation on all platforms so the Go vectors exercise the phone's crypto. `ed25519-dalek` 2.2 derives signing keys and verifies signatures strictly. `chacha20poly1305` 0.11 authenticates the Noise record and associated data, including the reserved rekey nonce. Both enable zeroization. `getrandom` 0.4 supplies OS entropy and an error aborts the operation.
- `sha2`, `hmac`, `base64`, `data-encoding`, `zeroize`, `url`, `serde`, `serde_json` and `futures-util` remain shared.
- **Key agreement and hashing dependencies**
  1. `x25519-dalek` `2.0.1` (`default-features = false`, features `["static_secrets", "zeroize"]`, BSD-3-Clause) — constant-time RFC 7748 X25519 supporting both static and ephemeral 32-byte keys (`ring::agreement` only supports random ephemeral keys). Note: raw private key bytes are preserved for phone signing-seed derivation; `x25519-dalek` applies RFC 7748 scalar clamping internally.
  2. `blake2` `0.10.6` (`default-features = false`, MIT OR Apache-2.0) — RFC 7693 BLAKE2s-256 for Noise hash and **HMAC-BLAKE2s-256** inside Noise's internal HKDF (`MixKey` / `MixKeyAndHash` / `Split`). (Pen's separate `JoinPSK`, `ServicePSK`, and `hybridKeys` derivations use **HKDF-SHA256**.)
  3. `ml-kem` `0.3.8` (`default-features = false`, features `["zeroize"]`, Apache-2.0 OR MIT, MSRV 1.89) — FIPS 203 ML-KEM-768 for Pen v1.14 hybrid key exchange (`PQMode::Prefer` on phones).
     - **Audit caveat explicitly recorded:** Per the `ml-kem` 0.3.8 README, `ml-kem` has **not** undergone an independent third-party security audit. Pen combines the ML-KEM-768 shared secret `ss` with Noise's X25519 split keys via `HKDF-SHA256(ss || k_i2r || k_r2i, salt = h, info = P + "/1 pq mlkem768" || ct, L = 64)` (`pen/internal/session/pq.go:147-180`), and we explicitly wipe `k_i2r`, `k_r2i`, `ss`, the HKDF `ikm` and `okm` buffers, and temporary key copies via `Zeroizing<...>` immediately after key derivation.
     - **Lockfile delta explicitly recorded:** Adds `ml-kem 0.3.8`, `keccak 0.2.3`, `module-lattice 0.2.7` (beside `ml-dsa`'s `0.2.4`), `kem`, `sha3`, `x25519-dalek 2.0.1`, `curve25519-dalek`, `blake2 0.10.6`.
     - **Encapsulation tuple order & zeroization:** Verify `ml-kem 0.3.8` `(ciphertext, shared_key)` ordering directly against Go's `ikHybrid` golden vector, wrap returned shared secrets immediately in `Zeroizing<[u8; 32]>`, and restrict deterministic keygen/encapsulation (`from_seed` / `encapsulate_deterministic`) strictly to `#[cfg(test)]` / test-only helpers so production handshakes exclusively draw entropy from the OS using `getrandom::fill`.
- **Relay TLS and Apple prelink**
  - On Apple platforms the Pen WebSocket client uses `native-tls` through Apple's Security framework, system trust anchors, hostname validation and SNI with a TLS 1.2 minimum. Other platforms retain the explicit rustls ring provider and WebPKI roots. A failed TLS connection never retries the relay in plaintext.
  - The standalone transport keeps its default Quinn feature and pinned QUIC behavior. The FFI opts out of that feature. The iOS device, simulator and Apple silicon host FFI graphs exclude both Quinn and ring. The release gate still requires `MH_SUBSECTIONS_VIA_SYMBOLS` on the actual prelinked object.

### 2.3 Cryptographic, Framing & Direct-Path Invariants

1. **X25519 validation:** Reject any public key not 32 bytes, with bit 255 set (`k[31] & 0x80 != 0`), `>= 2^255 - 19`, or matching any of the 7 libsodium low-order points (constant-time). Reject any all-zero DH shared secret (constant-time).
2. **Nonce & REKEY boundary (matching `flynn/noise@v1.1.0/state.go:28-30,56,73,113-118`):** Ordinary encrypt/decrypt permits nonces `0..=u64::MAX - 1` (`nonce == u64::MAX` is reserved for `REKEY()` and rejected for ordinary records!). After each record, if the next nonce is a multiple of `rekey_interval` (`65536` when negotiated, `1 << 20` legacy default), `REKEY()` computes `ChaCha20-Poly1305(k, nonce = u64::MAX, ad = "", pt = [0u8; 32])[0..32]` and replaces `k` while the nonce keeps counting.
3. **Build-bound channel & relay allowlist:** `ChannelTag` (`Release` = `goat2-pen`, `Dev` = `goat2-dev-pen`) and its matching allowlisted relays are bound at native build time (never selectable by untrusted JS input). Cross-channel handshakes fail with `4400`.
4. **Direct-path trust boundary & MagicDNS policy (`pen/internal/magicdns/magicdns.go:3-7`, `resolve.go:62-65,127-131,332-333`, `pen/mobile/direct_addrs.go:403-412,461-477,489-515`):**
   - **Direct IP literals (`ip:port`)** must validate as private/overlay addresses (RFC 1918, `100.64.0.0/10`, `fc00::/7`; loopback permitted only under explicit test configuration) — never public IPs, link-local, or IPv4-mapped IPv6.
   - **MagicDNS resolution (strict Tailscale-only boundary):** MagicDNS hostnames MUST be resolved **exclusively through Tailscale Quad100 (`100.100.100.100:53`)** — never via the OS/system resolver. If **any** returned address falls outside Tailscale's ranges (`100.64.0.0/10` or `fd7a:115c:a1e0::/48` — ordinary RFC 1918 private LAN addresses are **rejected**!), reject the **entire** DNS answer. Dial the validated IP literal directly without ever re-resolving the hostname.
   - **Identity- and epoch-bound caches:** Cached direct addresses and learned relays are keyed by `(nodeId, noisePub)` with a monotonic per-node/global unpair epoch counter (`forget_direct_addrs(node_id)` / `clear_direct_addrs()` bump the epoch so any in-flight async fetch from an earlier epoch is dropped rather than re-populating a removed or re-paired machine!).
   - Direct `ws://` dials disable HTTP redirects, ignore proxy environment variables, and never send relay `Authorization: Bearer` credentials.
   - Direct close codes are unauthenticated and suppressed (never treated as node `4401`); ONLY a Noise-authenticated explained refusal in message 2 (`{"v":1,"refused":"unlisted"|"unregistered"}\n`) ends the race on a direct path.
   - Relay `wss://` close `4401` with a non-empty reason text maps to `4403` (relay entitlement refusal, never node revocation).
   - Relay-free pairings (`relays.is_empty()` with `direct` non-empty) stay strictly relay-free; allowlisted fallback relays join ONLY when at least one allowlisted saved relay is present.
   - Direct winner `Confirm()` failure retries relay-only if relays are configured; cancel-after-confirm closes the confirmed session `1000` without mutating `RelayWinnerCache`.
   - `forget_direct_addrs(node_id)`, `clear_direct_addrs()`, `forget_relay_winners()`, and `forget_node_relay_winner(node_id)` bind cleanly to unpair and network-path-change flows.
5. **Receive & message bounds:** Pre-confirmation Pen link receive queue capped at **1 MiB**, raised to **16 MiB** upon confirmation (kind `0x04` stays 1 MiB); overflow closes with `4408`. Handshake message 1 <= 4096 B, JSON payload <= 2048 B, relay message <= 1 MiB, Noise plaintext <= 65,519 B, Pen stream DATA <= 65,518 B (512 KiB window), inner WebSocket message <= 8 MiB.

---

## 3. Phase 4B — Single-Library Rust FFI, ClientCore Ingress & Experimental Rollout Switch

### 3.1 Single-Library FFI (`crates/goat2-client-ffi/src/pen_transport_ffi.rs`)

- **Minimal `lib.rs` touch:** Exactly 2 lines (`mod pen_transport_ffi;` + `pub use pen_transport_ffi::{...};`) in `crates/goat2-client-ffi/src/lib.rs` to keep zero merge conflicts with Stage 1 & Stage 2.
- **Layer & fingerprint hygiene:**
  - `crates/goat2-client-ffi/Cargo.toml` (Layer 1) adds `goat2-mobile-transport.workspace = true` (Layer 0) and `tokio.workspace = true`.
  - `apps/mobile/modules/goat-pen-rs/scripts/link-state.cjs` adds `"crates/goat2-mobile-transport"` to `FINGERPRINT_CRATES` (enforced by `link-state.test.ts`).
- **Sync-only UniFFI & Runtime Lifecycle:**
  - Zero `async fn` exports (enforced by `crates/goat2-client-ffi/tests/bindgen.rs`).
  - `PenTransportManager` holds `runtime: Mutex<Option<tokio::runtime::Runtime>>` (2 worker threads, named `"goat-pen-rs"`, created inside `PenTransportManager::new` which itself is lazily called only on the first Rust socket open).
  - Every FFI entry runs inside `std::panic::catch_unwind(AssertUnwindSafe(...))`. A poisoned state mutex returns `PenTransportError::Poisoned` permanently.
  - **Lock ordering & zero-lock callbacks:** `state: Mutex<TransportState>` and `relay_winners: Arc<RelayWinnerCache>` are independent and NEVER nested. All `PenSocketListener` callbacks execute on worker tasks with **zero** manager locks held.
  - **Typed callback errors & fail-explicit termination for ALL 4 callbacks:**
    - `#[uniffi::export(with_foreign)] pub trait PenSocketListener: Send + Sync`:
      - `fn on_open(&self, socket_id: String, generation: u64, path_kind: PenPathKind) -> Result<(), PenListenerError>`
      - `fn on_text_frame(&self, socket_id: String, generation: u64, text: String) -> Result<(), PenListenerError>`
      - `fn on_binary_frame(&self, socket_id: String, generation: u64, payload: Vec<u8>) -> Result<(), PenListenerError>`
      - `fn on_close(&self, socket_id: String, generation: u64, event: PenCloseEvent) -> Result<(), PenListenerError>`
    - Foreign implementations MUST be nonblocking (hopping to their own serial queue/event emitter) and MUST hold only a `weak` reference to the owning module (zero retain cycles!).
    - Explicit failure handling for all four callbacks (every invocation wrapped in `catch_unwind`):
      - `on_open` returns `Err(_)` or panics → increment `listener_failures`, tear down the socket immediately with close code `1011`, and execute the terminal `on_close(1011)` transition once.
      - `on_text_frame` or `on_binary_frame` returns `Err(_)` or panics → increment `listener_failures`, tear down the socket immediately with close code `1011`, and execute the terminal `on_close(1011)` transition once (never silently dropping protocol frames!).
      - `on_close` returns `Err(_)` or panics → increment `listener_failures`, swallow safely after `catch_unwind`, and complete listener/socket release cleanly.
  - **Terminal-state listener retention, generation fencing & guaranteed settlement:**
    - Every socket carries a monotonic `generation: u64` and a terminal-transition `Mutex<TerminalState>` (`Open` → `Closing(listener)` → `Closed`).
    - **`close_socket`, `cancel_open`, task errors, callback errors, and `shutdown()`** all route through ONE `finish_socket_once(code, reason, clean, refusal_reason, error)` transition: it suppresses any further `on_open`/`on_text_frame`/`on_binary_frame`, **retains the `Arc<dyn PenSocketListener>` through the single `on_close(socket_id, generation, event)` delivery attempt**, and releases the `Arc` immediately after `on_close` returns!
    - Native bridges (Swift/Kotlin) and JS (`RustPenSocketAdapter`) fence all queued native events by `(socketId, generation)` so events queued before `closeSocket`/`cancelOpen`/`OnDestroy` never leak or reorder. In addition, `RustPenSocketAdapter` independently settles any outstanding `openSocket` promise on `cancelOpen`, `closeSocket`, or module teardown so an open promise or closing socket can NEVER strand even if native event dispatch fails.
  - **Task panic supervision:** Every spawned socket task is supervised via a join watcher so any unexpected Rust panic inside an async task routes through `finish_socket_once(1011, ...)` and releases its socket slot.
  - **Safe, idempotent `shutdown()`:** Flips `shutdown = true`, cancels all pending dials, closes all active sockets through `finish_socket_once` (delivering terminal `on_close` before dropping listeners), takes `Option<Runtime>` out of the lock, and runs `runtime.shutdown_timeout(Duration::from_millis(500))`. If `shutdown()` or `Drop` is ever invoked from inside a Tokio worker thread (`tokio::runtime::Handle::try_current().is_ok()`), it offloads `shutdown_timeout` to a dedicated short-lived `std::thread::spawn` so Tokio NEVER panics!
- **Strict Aggregate Memory & Socket Caps:**
  - Socket cap parity (`apps/mobile/modules/goat-pen/index.ts:645-653,795-805`): `PenTransportConfig` includes `enforce_socket_cap: bool` (matching Go-side conditional cap enforcement) and `max_active_sockets` (default 2, `+1` racer slot when `options.racer == true`), counting **active + in-flight pending opens together** against the cap when enforced, plus a hard safety ceiling `max_total_sockets = 16` even when uncapped so a runaway caller cannot exhaust file descriptors.
  - Outbound per-socket queue: bounded by BOTH **64 frames AND 8 MiB aggregate bytes** (`MAX_QUEUED_BYTES = 8 * 1024 * 1024`), FIFO ordered, `8 MiB` single-frame cap, `15s` write deadline per frame. Attempting to enqueue past either bound returns `PenTransportError::Backpressure` immediately without blocking the caller.
- **Per-Socket Binary Negotiation, SchemaBinary & Stage 1 Z1 Hook:**
  - Define internal `pub trait InboundBinaryProcessor: Send + Sync`:
    ```rust
    pub enum InboundBinaryOutcome {
        DecodedText(String),
        PassThroughBinary(Vec<u8>),
        Reject { close_code: u16, reason: String },
    }
    pub trait InboundBinaryProcessor: Send + Sync {
        fn process(&self, socket_id: &str, mode: ZstdGrantMode, payload: &[u8]) -> InboundBinaryOutcome;
    }
    ```
  - This aligns directly to Stage 1's locked signature `goat2_client_ffi::zstd_bridge::decode_z1(&[u8], mode) -> Result<String, BridgeError>` (`Ok(text) => DecodedText(text)`, `Err(BridgeError::Refused { close_code, reason }) => Reject { close_code, reason }`) without editing `zstd_bridge.rs` in Stage 4!
  - **Per-socket negotiation state & native grant application (BEFORE reading the next frame!):**
    - Each socket maintains explicit per-socket negotiation state: `offered_req_id: Option<String>`, `offered_tokens: Vec<String>`, `schema_binary_granted: bool`, `zstd_mode: ZstdGrantMode` (`Off | Raw | Dict`), `s2_acks: AckTracker`.
    - `PenTransportManager` exposes synchronous `offer_schema_binary(socket_id, req_id)` (sends `{"type":"transport_negotiate","reqId":req_id,"offer":["codec/schema-binary-v1","flow/credit-window-v1"]}` and records the offer) and `send_schema_binary(socket_id, text)` (encodes S0 SchemaBinary frame; refuses before grant with `1003`).
    - When the socket's reader loop receives a UTF-8 text frame matching `transport_negotiated` for `offered_req_id`, it validates and applies the grant **synchronously in the reader loop before reading the immediately following WebSocket frame** (matching `apps/mobile/modules/goat-pen/go/socket.go:605-651` so an S2 or Z1 binary frame right behind the grant is never falsely refused), and still delivers the `transport_negotiated` text frame to JS!
    - **Fail-closed ungranted binary rejection:** Even when an `InboundBinaryProcessor` is installed on the manager, each socket rejects any binary frame whose codec was NOT granted on **that socket** (`1003` before any grant; `1003` for `Z1` if `zstd_mode == Off`; `1003` for `GSB1` if `!schema_binary_granted`; `1002` for unknown magic while a binary codec is active).
    - When `SchemaBinary` (`GSB1`) is granted: decoded in Rust via `goat2_mobile_transport::frame::decode` + `AckTracker` (S2 sequence validation + automatic S2 ACK enqueue!), feeding the decoded UTF-8 JSON into ClientCore / `on_text_frame`.
    - `client_ws.zstd/1` (`Z1`) is NEVER offered unless a Z1 `InboundBinaryProcessor` is installed on the manager. Speech routes (`/ws/speech/*`) allow raw binary PCM16 frames natively.

### 3.2 Native Expo Bridge & ClientCore Ingress (`apps/mobile/modules/goat-pen-rs/`)

- `ios/GoatPenTransportBridge.swift` + `ios/GoatPenRsModule.swift` and `android/.../GoatPenTransportBridge.kt` + `android/.../GoatPenRsModule.kt`:
  - Lazy `PenTransportManager` creation on first `penOpenSocket` (zero Rust runtime threads when default `"go"` backend is active).
  - **Full `ClientCore` native ingress parity (handling ALL 3 `RawIngestAction` variants!):** When a Rust Pen machine socket fires `on_open`, `GoatPenTransportBridge` registers the open socket with `GoatClientCoreSockets` (`opened → route → closed`) with a native resync-sender calling `manager.sendText(socketId, resyncFrame)`. Every inbound UTF-8 frame (including SchemaBinary/Z1-decoded UTF-8 JSON!) passes through `ClientCoreEngine::classify_and_ingest_raw`:
    - `Consumed`: kept in Rust (zero JS crossing!), emits coalesced `onTransportActivity { socketId, sequence, frames, bytes }` per socket, and sends any `resync_item` directly on the Rust socket.
    - `ConsumedAndPassthrough`: applies in Rust, emits coalesced `onTransportActivity` + any `resync_item`, **AND still delivers the frame to JS** (`onPenSocketMessage`)!
    - `PassThrough`: delivers the frame to JS (`onPenSocketMessage`).
    - `on_close` detaches `ClientCoreEngine` deterministically before emitting `onPenSocketClose`.
  - Methods on `GoatPenRs`: `penTransportAvailable()`, `penOpenSocket(options)`, `penCancelOpen(requestId)`, `penSendText(socketId, text)`, `penSendBinary(socketId, base64)`, `penOfferSchemaBinary(socketId, reqId)`, `penSendSchemaBinary(socketId, text)`, `penCloseSocket(socketId, code, reason)`, `penSocketPath(socketId)`, `penForgetRelayWinners()`, `penForgetNodeRelayWinner(nodeId)`, `penForgetDirectAddrs(nodeId)`, `penClearDirectAddrs()`, `penTransportStats()`.
  - Events on `GoatPenRs`: `onPenSocketOpen`, `onPenSocketMessage`, `onPenSocketBinary`, `onPenSocketClose` (all carrying `{ socketId, generation, ... }`, plus existing `onTransportActivity`, `onCoreError`).
  - `OnDestroy` detaches sockets and calls `transport.shutdown()` outside the module lock.

### 3.3 Temporary Experimental Rollout Switch (`mobile.penTransport: "go" | "rust"`)

- **Module:** `apps/mobile/src/connection/penTransportSwitch.ts`
- **KV Key:** `goat.mobile.pen_transport.v1` in SQLite hot-shell KV (`defaultHotShellKvStore`).
- **Default:** `"go"` (100% of users stay on Go `GoatPen` untouched). Zero retired Part 12 flags restored.
- **Durable Launch Freeze & Activation-Gated 2-Crash Auto-Rollback:**
  - Schema: `{ schemaVersion: 1, preferred: "go" | "rust", pendingLaunches: number, rolledBack: boolean, lastRollbackAtMs: number | null }`.
  - **Durable storage check:** If `!isDurableHotShellStorageAvailable()` (SQLite failed and fell back to ephemeral memory), freeze launch on `"go"` (`source: "storage-error"`) so crash streaks are never silently lost.
  - **At startup (`App.tsx`):** `penTransportLaunch()` reads `goat.mobile.pen_transport.v1` once and freezes the launch decision on `globalThis.__GOAT_PEN_TRANSPORT_LAUNCH__`:
    - Missing/corrupt/unreadable or `preferred === "go"` or `rolledBack === true` → `active: "go"`. (If `pendingLaunches > 0` on a foreground launch, clears `pendingLaunches` to `0`.)
    - `preferred === "rust"` and `!rolledBack` and `pendingLaunches >= 2` (`PEN_TRANSPORT_CRASH_LOOP_LIMIT = 2`) → **auto-rollback!** Immediately persists `{ preferred: "go", pendingLaunches: 0, rolledBack: true, lastRollbackAtMs: now() }` and freezes launch on `active: "go"`, `source: "crash-loop"`.
    - `preferred === "rust"` and `!rolledBack` and `pendingLaunches < 2` → freezes launch on `active: "rust"`, `source: "override"` (does NOT increment `pendingLaunches` or start the 10s timer yet!).
  - **Activation-gated health accounting (`markPenTransportRustActivated()`):**
    - Called synchronously by `penTransportBridge.ts` right before the **first** actual Rust `penOpenSocket` call — ONLY AFTER confirming `GoatPenRs.penTransportAvailable() === true`!
    - **Effective backend freeze on fallback:** On an **unlinked build** (`penTransportAvailable() === false`) OR if `markPenTransportRustActivated()` fails to persist `pendingLaunches + 1`, the process freezes `effectiveBackend = "go"` (`fallbackReason: "unlinked" | "storage-error"`) for the remainder of the launch (so it never flaps between Go and Rust mid-launch, never burns crash budget on an unlinked build, and Settings accurately displays `"go"` as the effective active backend!).
    - **Background-to-foreground promotion:** If the process launched in iOS background (`AppState.currentState === "background"`), it waits until the first foreground Rust activation (or `AppState` transitions to `"active"` while Rust is active), then runs **exactly once** per launch:
      1. Synchronously persists `pendingLaunches: record.pendingLaunches + 1` BEFORE calling Rust native FFI (if write fails, freezes effective backend to `"go"` and falls back cleanly!).
      2. Arms the `10_000 ms` health timer (or clean transition out of `"active"` → background/inactive AFTER activation): when healthy, re-reads the current stored record (preserving any preference toggle made during the session) and writes `pendingLaunches: 0`.
  - Setting `"rust"` in Settings writes `{ preferred: "rust", pendingLaunches: 0, rolledBack: false }`, giving the next launch a fresh 2-crash budget.

### 3.4 Mobile Socket Adapter & Settings UI

- **Adapter (`apps/mobile/src/connection/penTransportBridge.ts` + `penSocket.ts`):**
  - Default (`active === "go"`): exact existing Go `GoatPen` code path, zero behavioral change.
  - Opt-in (`active === "rust"` and `GoatPenRs.penTransportAvailable() === true` and `purpose !== "pairing"`):
    - `RustPenSocketAdapter` exposes the exact `SchemaBinaryNative` methods (`offerSchemaBinary(socketId, reqId)` → `penOfferSchemaBinary`, `sendSchemaBinary(socketId, text)` → `penSendSchemaBinary`) so `schemaBinaryNative(native)` in `apps/mobile/src/connection/transportNegotiation.ts:46-53` works identically on Rust sockets!
    - `RustPenSocketAdapter.openSocket(options)` invokes `markPenTransportRustActivated()` (freezing effective backend to `"go"` on failure), calls `penOpenSocket(options)`, and returns a `Promise<string>` that resolves **only on `onPenSocketOpen`** and rejects on `onPenSocketClose` before open.
    - **Exact refusal marker parity with `apps/mobile/src/connection/penPaths.ts:22-49`:**
      - Authenticated Noise message 2 `refusalReason === "unlisted"` → rejects with `CodedError(code: "ERR_PEN_REFUSED", message: "ERR_PEN_REFUSED: ERR_PEN_UNLISTED: machine no longer lists this phone")` → `penFailureOf` returns `"not-listed"` → triggers `onNotListed`!
      - Authenticated Noise message 2 `refusalReason === "unregistered"` → rejects with `CodedError(code: "ERR_PEN_REFUSED", message: "ERR_PEN_REFUSED: ERR_PEN_UNREGISTERED: host registration unavailable")` → `penFailureOf` returns `"unregistered"` (passing, keeps retrying, NEVER triggers `onNotListed`).
      - Unknown authenticated `refusalReason` OR unexplained `4401` → rejects with `CodedError(code: "ERR_PEN_REFUSED", message: "ERR_PEN_REFUSED: not admitted (4401)")` → `penFailureOf` returns `"not-admitted"`.
      - **Never trust unauthenticated close text:** `ERR_PEN_UNLISTED:` / `ERR_PEN_UNREGISTERED:` markers are constructed ONLY from the Noise-authenticated `PenCloseEvent.refusal_reason` field, NEVER from arbitrary unauthenticated WebSocket close reason strings!
      - Relay `4403` (including relay `4401` with non-empty reason) → `ERR_PEN_OPEN` (never `ERR_PEN_REFUSED`); `4430` → `ERR_PEN_OVER_CAP`.
    - Buffers early messages/close arriving between `onPenSocketOpen` and `PenSocket`'s listener registration in FIFO order, fenced by `(socketId, generation)`, capped at `8 MiB` aggregate bytes, replaying in exact arrival order and guaranteeing exactly one terminal outcome.
    - Handles `cancelOpen(requestId)` cleanly across every stage (dialing, post-open-before-resolve, active), independently settling any pending open Promise so it can never strand even if native event dispatch fails.
    - Wires `forgetRelayWinners`, `forgetNodeRelayWinner`, `forgetDirectAddrs`, `clearDirectAddrs` across both Go and Rust backends when network path changes or a machine unpairs.
    - Note: non-socket Go `GoatPen` services (LAN discovery `NWBrowser`/`NSD`, pairing QR, HTTP file tunnel, push registration, account rooms, sleep ingress) remain on `GoatPen` during this side-by-side qualification stage.
- **Settings UI (`apps/mobile/src/features/settings/ExperimentalTransportSection.tsx`, mounted in `SettingsAboutRouteScreen.tsx`):**
  - Uses GOAT 2 semantic components & tokens only (`SettingsSection`, `SettingsSwitchRow`, `Notice`, `useGT`).
  - Searchable via `SETTINGS_SEARCH_TERMS.SettingsAbout` (`"experimental"`, `"transport"`, `"rust"`, `"pen"`).
  - Localized across all 9 mobile locale catalogs (`en`, `de`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh`).
  - Shows **effective** active backend (`getEffectivePenTransportBackend()`, reflecting fallback to `"go"` on unlinked builds or failed activation), restart-required notice when `preferred !== effective`, auto-rollback notice when rolled back after crashes, and unavailable state on unlinked builds.

---

## 4. Verification & Interoperability Plan

1. **Phase 4A (Go + Rust Golden Conformance):**
   - `cd pen && go test ./...` (runs both `pen/internal/session/conformance_vectors_test.go` private oracle AND `pen/conformance-vectors/conformance_test.go`!).
   - `cargo test --locked -p goat2-mobile-transport` (runs `pen_conformance_vectors` + unit tests + **real Rust-initiator ↔ Go-responder integration test** `pen_rust_to_go_interop` exercising live Go `session.Respond` + `stream.Splice` + WebSocket server over direct & relay paths, combined PQ+rekey, text + binary/Z1 frames, and explained refusal!).
   - `cargo clippy --locked -p goat2-mobile-transport --all-targets -- -D warnings`.
2. **Phase 4B (Single-Library FFI + Mobile + Repo Gates):**
   - `cargo test --locked -p goat2-client-ffi` (deterministic Swift/Kotlin `bindgen` asserting zero async exports, panic/poison safety, lock-free listener callbacks, callback-failure socket termination, aggregate 8 MiB byte budget, runtime teardown from inside & outside tokio worker, binary/Z1 processor hook, loopback WS-over-Pen).
   - `cargo clippy --locked -p goat2-client-ffi --all-targets -- -D warnings`.
   - `python3 scripts/check-layers.py --manifests`.
   - `pnpm --filter @goat/mobile test --maxWorkers=6` on all new/touched suites (`penTransportSwitch`, `penTransportBridge`, `penSocket`, `ExperimentalTransportSection`, `SettingsAboutRouteScreen`, `SettingsRouteScreen`, `settings-search`, `catalogs`, `link-state`, `startupModuleGraph`).
   - `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets`, `pnpm check:i18n`, `node scripts/check-discipline.ts origin/goat2 HEAD`.
3. **Linked Mobile Proof & Release Freeze Handoff:**
   - Linux lidge host cannot boot Xcode Simulator (`NOT RUN: iOS Release Hermes simulator proof`).
   - Flag exact final `headSha` for `thr_9e715430` to run linked `GOAT_MOBILE_REQUIRE_PEN_RS=1` Release Hermes iOS Simulator verification (`SIM_STACK_OK`) + screenshot upload via `scripts/pr-evidence-upload.sh`, plus Android `GOAT_MOBILE_REQUIRE_PEN_RS=1` linked verification on Android build host, covering: default `"go"` path, opt-in `"rust"` live Rust-to-Go connection (direct & relay), ClientCore activity, text/binary ordering, teardown, unlinked fallback, and forced 2-crash auto-rollback recovery.
   - `merge=false`, `0 ci:*` labels, NO `ui-screenshot-waived`.
4. **Independent Audits:**
   - Gate D-1: `codex / gpt-6.3-astra` (`high`/`default`, `role: "review"`) — PASS (0 P0/P1) before Phase B.
   - Phase C: Dual independent Code Auditors (separate threads from D-1):
     - Auditor #1: fresh `codex / gpt-6.3-astra` (`high`/`default`, `role: "review"`) — PASS (0 P0/P1).
     - Auditor #2: fresh `codex / xai/grok-4.7` (`role: "review"`) on exact final HEAD — PASS (0 P0/P1).

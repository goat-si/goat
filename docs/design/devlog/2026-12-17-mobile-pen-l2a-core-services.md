# Mobile Pen Phase 2 L2-A-core: pairing, account login, account room and push in pure Rust

## Goal
Phase 2 lane L2-A-core of moving the phone's Pen services from Go (`apps/mobile/modules/goat-pen/go`, `pen/mobile`) to the Rust
transport crate (design Rev 3, table "Phase 2" row L2-A, checklist rows 9, 10, 12, 23, 24, 25). This slice is the pure Rust core
only, in `crates/goat2-mobile-transport/src/svc/`: no UniFFI, Swift, Kotlin or TypeScript changes (a later lane adds the
`GoatPenRs` methods and the group switch). Users see no change from this PR.

Class C4: authentication, account admission, a new crypto dependency (AES-GCM), bearer handling, wire compatibility with the Go
daemon, relay and login service.

## Baseline & audit evidence
Baseline: origin/goat2 9c6d9c4d62 (#6232, 2026-12-17), which already holds #6231 (closed dial API `pen/session.rs`, account
admission state machine `pen/account.rs`, real goat2-pen harness `crates/goat2-client-ffi/tests/pen_go_support/mod.rs`).

Oracle read at that commit:

- Pairing handle: `apps/mobile/modules/goat-pen/go/pairing.go` `Pairing.Request`: GET/POST only, path must start with one `/`,
  one request at a time (mutex), `Content-Type: application/json`, empty body sent as none, `Host` = node id, a deadline closes
  the stream, body read capped at `maxMessageBytes` (8 MiB) + 1 and an oversize body closes the stream. `pen/mobile/mobile.go`
  `Pair`: kind 0x03 service-pair, SAS = `PairSAS(h)`, code = `PairCode(SAS)`, SAS b64url.
- Pairing flow (stays in TS, the Rust core must serve it): `packages/pen-protocol/src/client/pairingFlow.ts` (POST
  `/api/pen/pair` -> 409/202, post-202 marker, long-poll `GET /api/pen/pair/result` (204 = still held), 200 identity, stream loss
  after 202 -> Checking: probe the pending key with a listed dial every 30 s for 10 min, one deadline, no probe after it) and
  `apps/mobile/src/connection/penPairing.ts` (response classification: 200 needs non-empty `deviceId`, `environmentId` and a
  non-blank `label`; 409 needs a string `reason`; request timeout 35 s because the host holds the poll 25 s; device name/platform
  normalization `pairingDevice`).
- Account login: `pen/mobile/account_auth.go` (`StartMobileDeviceLogin`, `PollMobileDeviceToken`, `SignInWithApple`,
  `mobileSignInResult`, `slugDeviceNameForLogin`, `RequestAccountPhoneAdmit`, `FetchAccountRoomKey`),
  `apps/mobile/modules/goat-pen/go/account_auth.go` (`encodeMobileDeviceTokenResult` bridge JSON), `pen/internal/login/client.go`
  (`/v1/device/start` 200/409/429, `/v1/device/token` 200/428 pending/429 slow_down/410/403/409, `/v1/apple/signin`
  200/403/409, redirects refused, body cap 1 MiB, `verifyToken`: assertion verifies under the returned login key, is for the
  phone's two keys, `iss` equals the client URL, and names the token's account).
- Room key: Go `FetchAccountRoomKey` writes the HTTP request with a raw `Secure.Send` and reads raw records, but the daemon's
  listed delivery runs DATA/FIN/CREDIT framing (`pen/internal/daemon/clients.go` `serveClient` -> `stream.Splice`), so the Go path
  does not interoperate with a real daemon (design checklist row 23). The host answers `{"accountId","meshId","roomKey" (43-char
  b64url),"relayUrl"}` (`crates/goat2-host-ws/src/account_manage_http.rs` `phone_get_room_key`).
- Account room: `pen/mobile/account_room.go` (tag `SHA256("pen-account-room-tag-v1\0"||acct||0||key)`, encryption key
  `HKDF-SHA256(ikm=key, salt=acct, info="pen-account-room-presence-v1\0"||acct, 32)`, envelope `01||nonce12||AES-256-GCM(ct)` with
  AAD = the info string, challenge `"pen-account-room-v1"||origin||0||acct||0||challenge32`, answer `signPub||sig||tag` (128 B), one
  ping/pong before "connected", early binary frames buffered up to 256 frames / 512 KiB and replayed with one snapshot emission
  (#6232), cached AEAD, presence capped at 512 with oldest-eviction, ping 25 s / pong 5 s, backoff 250 ms doubling to 15 s,
  network states wifi/cellular/offline/background/foreground). Relay: `pen/internal/relayserver/accountroom.go` (entitlement
  required, scope `account_room`, account must match, 256 cached snapshots replayed on join).
- Push: `pen/mobile/push.go` (canonical register/unregister messages, strictly increasing ms clock, base URL https or loopback
  http, redirects refused, response cap 64 KiB, 2xx/200-204-404 rules, silent badge sync strict JSON <= 4096 B),
  `apps/mobile/modules/goat-pen/go/push.go` (errors keep only "answered <status>", entitlement and token redacted).
- Daemon: `pen/internal/daemon/phone_account_admit.go` (kind 0x04 needs a bound account, assertion checked against the binding,
  assertion noisePub must equal the session key, queued reply with the SAS code) and `clientops.go` (`service.invite`).
- Real servers available to tests: `goat2-pen relay serve` (`--entitlement-key kid=<pub>`, `--allow-anonymous-uplink`, APNs via
  `PEN_APNS_*` env), `pen/internal/logintest/cmd/logintest` (fake login service, `--approve sub,email`), `goat2-pen login
  --login-url .. --yes --no-service` (binds the running daemon's mesh to the account, `pen/scripts/loginnode.sh`).

## Plan

### Files (strict ownership: only these)
- new `crates/goat2-mobile-transport/src/svc/mod.rs` (declares only `pairing`, `login`, `room`, `push`), `src/lib.rs` gains `pub mod svc;`
- new `src/svc/pairing.rs`, `src/svc/login.rs`, `src/svc/room.rs`, `src/svc/push.rs`
- new tests `crates/goat2-mobile-transport/tests/svc_l2a_vectors.rs` (Go oracle bytes), `tests/svc_l2a_interop.rs` (real
  goat2-pen relay + daemon + logintest; reuses `goat2-client-ffi/tests/pen_go_support/mod.rs` read-only through `#[path]`)
- `crates/goat2-mobile-transport/Cargo.toml` + `Cargo.lock` (dependencies below), this devlog.
- Read-only reuse, never edited: `pen/{client,session,account,login,identity,wire,noise,failback}.rs`, the harness module.

### Dependencies (C4)
- `aes-gcm 0.11.1` (`default-features = false`, `aes`, `alloc`, `zeroize`): the only new crate family (adds `aes`, `ghash`,
  `polyval`, `ctr`), same `aead 0.6` / `cipher 0.5` as `chacha20poly1305 0.11`. Nonces from the existing `getrandom`.
- From the lock, newly direct: `hyper 1` (`client`, `http1` only), `hyper-util` (`tokio`, for `TokioIo`), `http-body-util`;
  per target `tokio-rustls 0.26` (`default-features = false`, `ring`; not Apple) and `tokio-native-tls 0.3` (Apple), matching
  the TLS stacks the relay WebSocket client already uses (rustls + webpki roots on Android/Linux, native-tls on Apple).
- HKDF-SHA256 is written over the existing `hmac`/`sha2` (the one in `noise.rs` is private); no `hkdf` crate.
- Gates: `apps/mobile/modules/goat-pen-rs/scripts/check-apple-deps.sh` (no ring/aws-lc/quinn on Apple), `scripts/check-layers.py
  --manifests` (layer 0 keeps no workspace deps).

### A. Shared HTTP/1.1 core (inside `pairing.rs`, `pub(crate)`)
`http1_exchange(io, request, body_cap, header_cap)`: hyper http1 client connection over any `AsyncRead + AsyncWrite` (`PenIo`
or a TLS/TCP stream), connection driver task owned by the caller, response body read frame by frame and refused at cap + 1, no
redirect following, header buffer bounded (`max_buf_size`). `https_request` (inside `login.rs`, `pub(crate)`, used by login and
push): one connection per request (no pool), TCP + platform TLS (rustls with webpki roots and TLS 1.3 like the relay client;
native-tls TLS >= 1.2 on Apple), `http://` only for loopback hosts and only when the caller's policy allows it (tests).

### B. `svc/pairing.rs`: ServicePair handle and pairing exchange
- `ServicePair::open(dial opts, identity, winners, cached, cancel, canceled_flag, service, invite_secret)`: `dial_session` with
  `PenSession::ServicePair`, then `splice_pen_stream` (framed), then one hyper http1 connection. Exposes `code()` (6 digits),
  `sas_b64()`, `handshake_hash()`.
- `request(method, path, json_body, timeout)`: Go `Pairing.Request` rules (GET/POST, path rules, serialized, `Host` = node id,
  JSON content type, empty body = none, POST sends `Content-Length: 0`), body cap 8 MiB: an oversize body or a timeout closes the
  stream (later requests fail). `close()` closes the stream and fails an in-flight request. Response = status + body.
- `classify(resp) -> PairAnswer` = `{Accepted202, Waiting204, Paired{device_id, environment_id, label}, Refused{reason}}` with
  penPairing.ts validation (unknown status or invalid body = error); `submit(body)` = POST `/api/pen/pair` + classify,
  `poll()` = GET `/api/pen/pair/result` + classify, request timeout 35 s.
- `PairRequestBody` + `pairing_device(name, platform, app_version)` normalization (penPairing.ts `pairingDevice`).
- `run_pair_exchange(pair, body, hooks) -> PairExchange`: the channel part of `runPairing`: submit -> 409 Refused / non-202
  NotPaired / 202 -> `hooks.mark_post_202()` (false = Superseded) -> `Code` shown via `hooks.show_code` -> poll loop (204 ->
  `hooks.still_owner()`; 200 Paired; 409 Refused; error or other status after the marker -> `NeedsChecking`, the lost-200 case).
- `confirm_by_probe(prober, clock, cancel) -> Checking{Issued{device_id}, NotConfirmed, Canceled}` (design 5.6, pairingFlow.ts
  `checking`): one 10 min deadline from the start, a probe starts at least 30 s after the previous one started, no probe starts
  after the deadline and one still unanswered at it is ignored, a probe error counts as not issued. Clock = the existing public
  `pen::failback::FailbackClock` trait (tests inject a manual clock); `ListedProbe` = `dial_session(Listed{goat2, refusal})`
  with the pending key, close 1000, issued = confirmed session.

### C. `svc/login.rs`: device login, Apple, account admission
- `LoginPolicy { allow_loopback_http }` (production false: the login URL must be https). Bearer-free (the login service takes
  Ed25519 proofs only).
- `start_device_login(identity, url, provider, device_name, timeout)`: `start_message` proof, provider google|github (apple
  refused, empty -> google), slugged name (Go `slugDeviceNameForLogin`), 409/429/other errors typed, verification URI fallback
  (`<url>/device?code=<user>`), `expiresIn <= 0 -> 600`, `interval < 2 -> 5`.
- `poll_device_token(identity, url, device_code, timeout) -> DevicePoll{Pending{slow_down}, SignedIn(MobileSignIn)}`,
  410 Expired, 403 Denied, 409 Conflict{code}, others Http{status} (no body in the error text).
- `sign_in_with_apple(identity, url, device_name, identity_token, authorization_code, nonce, timeout)`: nonce required, proof
  over `apple_signin_message`, any failure or a non-apple account -> one opaque error (provider responses can carry credentials).
- `MobileSignIn` (assertion JSON, entitlement in `Zeroizing`, Debug redacted) built by Go's `mobileSignInResult` rules, members
  with the channel's compiled relays; `to_bridge_json()` = Go `encodeMobileDeviceTokenResult` shape.
- `admit_account_phone(...)` = `pen::account::account_phone_admit` (unchanged) re-exported as the service entry point.

### D. `svc/room.rs`: room key fetch and account room presence
- `fetch_account_room_key(...)`: `dial_session(Listed{service, ask_refusal: true})` + `splice_pen_stream` (framed) + GET
  `/api/account/room-key` (`Host` = node id, `Accept: application/json`, `Connection: close`), whole response <= 8 KiB, in
  memory only, buffers zeroized; result `{status, account_id, mesh_id, room_key: Zeroizing<String>, relay_url}` (non-200 keeps only
  the status), `decode_room_key` -> `Zeroizing<[u8; 32]>`.
- Crypto: `room_tag`, `room_enc_key` (HKDF), `RoomCipher` (cached AES-256-GCM, zeroized on drop), `seal`/`open` envelopes,
  `challenge_message`, `auth_answer` - byte-equal to Go (vectors).
- `PresenceBook`: Go snapshot/delta/`insertBoundedPresence` semantics (512 cap, fresher local entry wins, oldest evicted),
  snapshot JSON sorted by node id.
- `AccountRoomSub::subscribe(handle, identity, account_id, room_key, relay_url, entitlement, listener, policy)`: Go run loop
  (pause/backoff/wake), WebSocket with `Authorization: Bearer` only when an entitlement is set AND the relay is an approved TLS
  origin (https/wss and, with `enforce_relay_allowlist`, on the channel's allowlist; loopback http only with the test policy),
  challenge auth, ping/pong readiness, early frames 256 / 512 KiB replayed with one snapshot, pong liveness, `publish_presence`,
  `update_network_state`, `snapshot_json`, `stop` (no listener call after stop except the final "stopped", keys and entitlement
  zeroized). Listener calls run on one task in order (Go's single callback goroutine).

### E. `svc/push.rs`
Canonical messages, process-wide strictly increasing ms clock, `register_push_device` / `unregister_push_device` with the
Go request shapes and headers (`X-Pen-Timestamp`, `X-Pen-Signature`, `X-Pen-Sign-Pub`, `X-Pen-Account-Id` on DELETE, bearer when
an entitlement is set and the base URL is an approved TLS origin), 64 KiB response cap, redirects refused, errors carry only the
status (never body, token or entitlement), token and entitlement in `Zeroizing`; `SilentBadgeSync` new/encode/parse (strict JSON:
unknown, duplicate and trailing data refused).

### F. Tests (failure first)
1. Go oracle vectors (`tests/svc_l2a_vectors.rs`), generated once by a temporary in-package Go test (not committed; command in
   this devlog): room tag, HKDF key, a Go-sealed envelope Rust must open (and a Rust-sealed one checked by AES-GCM open), challenge
   message and the deterministic Ed25519 auth answer for the vector 05 phone identity, push register/unregister messages and
   their deterministic signatures for that identity, silent badge sync bytes, login device-name slugs, bridge JSON of a sign-in.
2. Unit tests in each module (in-process, no network): pairing over a tokio duplex with a hand-written HTTP peer: 8 MiB accepted,
   8 MiB + 1 refused and the stream closed, timeout closes the stream, close() fails an in-flight request, requests serialized,
   path/method refusals, 202/204/200/409 classification and invalid bodies, the exchange driver (202 -> 204 x N -> 200, 409,
   stream loss after 202 -> NeedsChecking, superseded), confirm_by_probe with a manual clock (30 s spacing, 10 min deadline, late
   answer ignored, cancel). Room: presence book cases ported from `account_room_liveness_test.go`, early-frame caps, single replay
   emission, pong timeout, stop-from-callback, bearer policy. Push: Go error redaction cases (`push_test.go`), redirect refusal,
   status rules, badge parse refusals. Login: status mapping, issuer/key/account binding refusals, Apple opaque errors.
3. Real-server harness (`tests/svc_l2a_interop.rs`, unix, Go required like `pen_go_interop`):
   a. service invite pairing: harness daemon + relay, a test goat2 program that registers, arms `service.invite`, runs PENSVC/1,
      checks the pairing identity line's `sas` equals the phone's, serves POST 202 / GET 204 then 200 after listing the phone;
      then the phone dials as a listed client and fetches the room key over the framed stream.
   b. lost 200: the program lists the phone and drops the stream after 202; `confirm_by_probe` with a real listed probe pairs it.
   c. account admission: logintest + `goat2-pen login` binds the daemon's mesh; the phone runs device login start/poll against
      logintest, then `admit_account_phone` gets `queued` with the SAS-checked code; the program approves (`phone.account.answer`)
      and lists the phone; the phone then fetches the room key.
   d. account room: relay with an entitlement key; two Rust subscriptions with a minted entitlement exchange encrypted presence,
      a late joiner gets the relay's cached replay as one snapshot; no entitlement -> refused.
   e. push: relay with APNs env (generated P-256 key file) and an entitlement key; register, then unregister, through the real
      relay; a wrong entitlement is refused with an error that carries neither token nor entitlement.
   Every child isolated (scratch root, scrubbed env), readiness proved before any scenario deadline, reaped on drop.

### Verification floor
`cargo test --locked -p goat2-mobile-transport` (unit + vectors + interop), `cargo clippy -p goat2-mobile-transport --all-targets --
-D warnings`, `cargo fmt --check`, `check-apple-deps.sh`, `scripts/check-layers.py --manifests`, `pnpm check:ratchets`, `pnpm
check:discipline`, `git diff --check`, new interop tests 50 runs under load (RUST_TEST_THREADS=4 + busy cores) on this lane
machine; Astra 6.3 code review 0 P0 / 0 P1.

### Out of scope (later lanes)
UniFFI/Swift/Kotlin/TS wiring and the pairingAccount/push group switches; GOAT 1 pairingFlow store logic (stays in TS);
sleep ingress attached to the room (L2-C); `ci-select-rust-crates.py` (already maps `pen/` changes to this crate since #6231).


## Plan review round 1 (Astra 6.3 high/default, FAIL: 3 P1) and the plan changes

- P1-1 lost-200 probe: a confirmed Noise session is not issuance (the daemon may still refuse delivery after confirmation,
  `pen/internal/daemon/clients.go` `serveClient`). `ListedProbe` now does `dial_session(Listed)` + `splice_pen_stream` +
  `upgrade_inner_websocket_with_cancel(.., "/ws")` (as penPairing.ts `probe` opens a real socket), then closes 1000; issued only
  after the inner 101. Each probe is bounded by 30 s. Test: a program whose PENSVC/1 greeting refuses (bad proof) makes a
  confirmed-but-undelivered session, and the probe reports not issued; a real listed program reports issued.
- P1-2 bearer: tungstenite 0.28 traces the serialized client request (Authorization included) at TRACE
  (`tungstenite/src/handshake/client.rs`). The account room therefore does its own upgrade: hyper http1 client with
  `with_upgrades()` sends `GET /v1/account-room/<acct>` with `Upgrade: websocket`, `Sec-WebSocket-Key` (tungstenite
  `generate_key`), `Sec-WebSocket-Version: 13` and the bearer; it requires 101 and a `Sec-WebSocket-Accept` equal to
  `derive_accept_key`; any other answer (3xx included) is a failure and nothing is followed; then
  `WebSocketStream::from_raw_socket(Role::Client)` over the upgraded IO. Push and login already go through hyper only. Bearer
  origin policy (`RelayCredentialPolicy`): an entitlement is sent only to an https relay that is on the channel's compiled
  allowlist (`wire::allowed_relays`); a relay outside it with an entitlement refuses before any connect. The only exception is the
  test policy `allow_loopback_http`, which admits `http://127.0.0.1|[::1]|localhost` and nothing else. The same policy gates the
  push bearer. Test: a capturing `log` logger at TRACE (dev-dependency `log`) during a real relay subscription and push call with
  a sentinel entitlement; the sentinel never appears in any record; a non-allowlisted origin with an entitlement is refused without
  a connect.
- P1-3 room limits (Go `account_auth.go`, `account_room.go`): room-key fetch bounded as a whole by 10 s (default when 0); dial
  through upgrade, challenge, answer and ready pong bounded by one 10 s auth deadline; publish write bounded by 5 s; the WebSocket
  config sets `max_message_size = max_frame_size = 64 KiB + 64` before the first read; a publish whose envelope exceeds the relay's
  65,536-byte ceiling is refused (plaintext <= 64 KiB - 32 as Go). Timings live in `RoomTimings` (defaults = Go); tests shorten
  only the deadline they expect to fire. Tests (in-process WebSocket peer): stalled auth (no challenge) ends at the auth deadline,
  stalled pong, a publish to a peer that stopped reading ends at the publish deadline, stop during connect, an oversized message
  sent as several small fragments is refused before it is buffered whole.
- P2 pairing: the exchange checks `hooks.canceled()` after every response and before accepting a 200 or a probe result; a 409
  reason outside `mismatch|declined|expired|full` maps to "the machine refused this pairing" (penPairing.ts). Store promotion stays
  in TS.
- P2 room key: accepts the host's real shapes (`epoch` positive when present, `relayUrl` string or null/absent); account and mesh
  matching stays in TS; the 8 KiB bound counts every byte read from the stream (head and body) through a counting reader below hyper.
- P2 login: interval normalization = Go's two steps (service answer < 1 -> 2, then < 2 -> 5: missing/0 -> 2, 1 -> 5, 2 -> 2),
  `verificationUriComplete` wins over `verificationUri`; Apple needs a non-blank identity token and nonce; 409 codes map to a closed
  enum (unknown -> Other) so no service string reaches errors or Debug.
- P2 harness: `tempfile` and `log` as dev-dependencies; the specialized relay, CLI login, registration-with-invite and
  program adapters live inside the integration test (the shared harness keeps private helpers; it is only reused for
  build/Root/Node/poll_until); APNs relay gets its own `PEN_PUSH_STORE_PATH` in the scratch root; CLI login passes the scratch relay.
- P2 evidence: Go vectors are generated from a scratch copy through `go test -overlay` (no file in the checkout; command below).
  Rust sealing with the Go envelope's nonce must give the Go bytes (unit test in `room.rs`). Replay test: two publishing
  identities stay connected and both publish, then a third joins and gets exactly one snapshot callback holding both (FIFO barrier
  as `account_room_liveness_test.go`). Push clock tests with equal and backward clocks. Failure-first mutations are recorded below
  for each critical invariant.

Go oracle command (scratch, nothing in the checkout): a test file `zz_l2a_oracle_vectors_test.go` in package `mobile` mapped with
`go test -overlay <scratch>/overlay.json ./mobile -run TestZZL2AOracleVectors -count=1 -v` from `pen/`; identity = vector 05
`phoneFromNoiseKey` (32 x 0x7a), account `acct_vec-1.a:b`, room key bytes 0..31, origin `wss://relay.example`, challenge
0xa0..0xbf, push `dev-1`/`acct_1`/ios/`abcdef0123`/production/1767225600123.

## Build record (B) and deviations from the plan

- Files as planned: `src/svc/{mod,pairing,login,room,push}.rs` plus `src/svc/room/subscription.rs` and `src/svc/login/https.rs` (ratchet splits, below) with unit tests in `src/svc/{pairing,login,room,push}/tests.rs`
  (in-crate so the Go vector checks can reach `RoomCipher::seal_with_nonce`, which stays private), and
  `tests/svc_l2a_interop.rs`. The Go oracle vectors live in those unit tests (`room/tests.rs`, `push/tests.rs`,
  `login/tests.rs`) instead of a separate `tests/svc_l2a_vectors.rs`.
- The shared HTTP/1.1 core (`http1_connect`, `read_body_capped`, `CappedIo`, `zeroizing_bytes`) is `pub(crate)` in
  `pairing.rs`; the HTTPS client (`connect_origin`, `https_request`) is `pub(crate)` in `login.rs`; `RelayCredentialPolicy` is
  public in `room.rs` and used by push. `svc/mod.rs` declares only the four L2-A modules.
- An over-cap login or push answer is an error (Go truncates it with a `LimitReader` and then fails to parse it).
- Pings wait for the outstanding pong (Go's pinger blocks the same way); the first build re-armed the pong deadline on every
  tick, which a unit test with a ping interval shorter than the pong timeout caught.
- `check_upgrade_answer` (review round 2 P2): 101, `Upgrade: websocket`, `Connection` naming `upgrade`, the accept key, and
  no extension or subprotocol; the request carries `Host`, `Connection: Upgrade`, `Upgrade`, version 13 and a fresh key.
- Replay barrier (review round 2 P3): both publishers see each other before the third subscriber joins.

## Check record (C)

Commands run on the lane machine (the base 9c6d9c4d62 plus this change):

- `cargo test --locked -p goat2-mobile-transport`: lib 108 passed (54 in `svc`), pen_conformance_vectors 7, pen_rust_to_go_interop 7,
  quic_loopback 4, svc_l2a_interop 6, doc 0; 0 failed.
- `cargo clippy --locked -p goat2-mobile-transport --all-targets -- -D warnings`: clean. `cargo fmt --check`: clean.
- `cargo check --locked -p goat2-client-ffi --all-targets`: builds (the FFI crate links the new dependencies).
- `apps/mobile/modules/goat-pen-rs/scripts/check-apple-deps.sh`: passed for aarch64-apple-ios, aarch64-apple-ios-sim and
  aarch64-apple-darwin (no ring, aws-lc or quinn in the Apple FFI graph).
- `python3 scripts/check-layers.py --manifests`: 67 crates, 0 violations.
- Real servers (`svc_l2a_interop`, goat2-pen relay + daemon built from `pen/`, logintest): invite pairing 202 -> 204 -> 200 with
  equal SAS on both ends and the room key over the framed listed stream; lost 200 -> `NeedsChecking` -> `confirm_by_probe` issued;
  a confirmed Noise session whose delivery the program refuses is not issued, nor is an unlisted key; device login -> account
  admission (queued, SAS-checked code equal to the daemon's pending card) -> `phone.account.answer` approved -> room key; two
  relay-room publishers, a late joiner's first callback holds both nodes and a live frame is the second; no entitlement is refused;
  push register/unregister through a relay with APNs and a push store, forged entitlement 403, none 401, errors without the token
  or the entitlement; the TRACE capture saw tungstenite records and never the entitlement or the push token.

Failure-first mutations (each made the named test fail, then was reverted):

| Invariant | Mutation | Failing test |
|---|---|---|
| 8 MiB pairing cap | cap + 1 | `an_answer_of_8_mib_is_read_and_one_byte_more_closes_the_stream` |
| cancel before a 200 | drop the check after a poll | `a_cancel_wins_over_a_200_that_arrives_after_it` |
| probe needs delivery + inner upgrade | issued right after the Noise dial | `a_probe_needs_the_delivery_and_the_inner_upgrade_not_only_noise` (real daemon) |
| one snapshot per replay | emit per replayed frame | `a_subscription_replays_once_publishes_and_sends_the_bearer_only_on_the_upgrade` |
| bearer origin policy | approve every origin | `an_entitlement_never_goes_to_an_unapproved_relay` |
| 8 KiB combined room key cap | never trip `CappedIo` | `a_room_key_answer_over_8_kib_in_all_is_refused` |
| pong wait | re-arm the pong deadline on every tick | `a_peer_that_stops_answering_pings_fails_the_pong_deadline` |
| 256 early frames | 257 | `more_than_256_early_frames_end_the_connection` |

- `pnpm check:ratchets`: passed after `svc/room.rs` was split (the first run failed `rust-file-lines-over-1000` 135 / 134 with
  `room.rs` at 1441 lines; the WebSocket upgrade and the subscription loop moved to `svc/room/subscription.rs`, public items
  re-exported, so `room.rs` is 709 lines and `subscription.rs` 742). `node scripts/check-discipline.ts origin/goat2`: 0 findings.
  `git diff --check`: clean.
- Load proof (AGENTS.md short-deadline rule, the lane Mac Studio, never the owner's laptop): the `svc_l2a_interop` binary and the
  lib's `svc::` tests, 50 runs each, `RUST_TEST_THREADS=4` with 8 busy cores: 0 failures; every busy loop reaped by the script's trap.

## Code review round 1 (Astra 6.3 high/default, FAIL: 1 P1, 6 P2, 2 P3) and the fixes

All nine were fixed in this PR (none deferred):

1. P1 the public `enforce_relay_allowlist: false` let a credential go to any https relay. The field is gone: an
   entitlement goes only to an https relay on the channel's compiled allowlist, under every policy; the only other origin
   is `http` loopback with the test-only `allow_loopback_http`. Test `no_policy_sends_a_credential_to_an_unlisted_https_relay`
   (every channel x loopback flag).
2. P2 close vs a completed answer: the request's `select!` is biased toward the close, and an answer that completes after a
   close is refused and the connection dropped. Test `a_close_that_lands_with_the_answer_wins` (the close fires inside the
   read that delivers the answer). Mutation note: removing both guards did not make the test fail in 20 runs: hyper delivers
   the head and the body on separate driver turns, so the close is always observed first; both guards stay as defense.
3. P2 a timed-out publish could be sent later: `Outbound` carries the publish's one deadline; the writer drops a frame whose
   caller gave up or whose deadline passed and writes with the remaining time (`publish_still_wanted`, unit test).
4. P2 the auth answer (signPub, signature, room tag) passed through tungstenite's frame TRACE: the challenge is read and the
   answer written as raw frames on the upgraded stream (`read_challenge_frame`, `write_masked_binary`, masked, RFC 6455
   5.2) before tungstenite wraps it. The interop TRACE check now also refuses the room tag in hex and as escaped bytes.
5. P2 secret copies: request bodies and bridge JSON are serialized from borrowed structs into one exactly sized zeroizing
   buffer (`to_zeroizing_json`); wire strings holding a device code, an assertion, an entitlement or a room key decode
   straight into `Zeroizing` (`SecretString`); the poll proof message is zeroized; `svc/mod.rs` now states that transient
   copies inside serde_json, hyper and the TLS stack are not covered.
6. P2 positional arrays: refusals, identities, tokens, room key answers and badge syncs must be JSON objects; the assertion
   takes exactly `body` and `sig` (unknown, duplicate or missing members refused, Go strictjson). A positional refusal after
   the 202 now leads to Checking. Tests in pairing, login, room and push.
7. P2 stop barrier: listener calls run under a gate; `stop()` (first or concurrent) returns only after an in-flight call
   finished, except from inside that subscription's own listener call (a thread-local marker), and `stopped()` wakes every
   waiter (watch channel). Test with a listener call held 300 ms, two concurrent stops and three waiters.
8. P3 the probe closes with 1000 (penPairing.ts) and completes the close handshake inside the one 30 s budget; the interop
   program records the close code. (Without waiting for the close reply the frame was sometimes lost when the stream dropped.)
9. P3 a room key `epoch` of 0 is refused; an unknown 409 code is `LoginConflict::Other` (the amended plan).

Failure-first mutations for these fixes (each failed its test, then was reverted): credential policy approving every https
origin (`no_policy_sends_a_credential_to_an_unlisted_https_relay`), no stop barrier
(`stop_returns_only_after_a_listener_call_in_flight_and_every_waiter_wakes`), the auth answer sent through tungstenite
(`phones_share_sealed_presence_through_a_real_relay_room_and_a_late_joiner_gets_one_snapshot`: "the room tag reached a log
record"), unknown assertion members ignored (`token_and_assertion_shapes_are_strict`), publish discard disabled
(`a_publish_is_written_only_while_its_caller_waits_and_before_its_deadline`).

- Load proof after the round 1 fixes: both binaries again 50 runs each, `RUST_TEST_THREADS=4` + 8 busy cores, on top of an
  ambient load average near 61 from other lanes on the machine: 0 failures; busy loops reaped.

- The round 1 fixes brought `svc/login.rs` to 1025 lines (ratchet 135 / 134 again); its HTTPS client moved to
  `svc/login/https.rs` (re-exported), so `login.rs` is 774 lines; `pnpm check:ratchets` passes again.

## Code review round 2 (Astra 6.3, continueFrom: FAIL, 1 new P1) and the fix

Round 2 marked 8 of 9 round-1 items CLOSED; item 7 had a new P1:

- P1 `stopped()` could wait forever: `watch::channel(false).0` dropped the only receiver, so a final `send(true)` with no
  waiter yet failed and left the value false (tokio 1.54 `watch`). Fix: `send_replace(true)`. Test
  `a_late_stopped_call_returns_after_the_final_callback_already_ran` (waits for the final "stopped" callback first);
  failure-first: with `send(true)` it times out (`Elapsed`), with `send_replace` it passes.
- P2 the close-race fixture announced `Content-Length: 62` for a 61-byte body, so it never delivered a complete answer. Fixed
  (length from the body). Mutation now observable: both guards removed -> 10 of 20 runs fail; the biased select alone -> 0 of
  20 (the recheck stays as a second guard).

Per the lane brief (review rounds continue until 0 P0/P1) the P1 fix goes to the same reviewer for a confirmation check.
- Load proof on the final code: both binaries, 50 runs each, `RUST_TEST_THREADS=4` + 8 busy cores: 0 failures.

## Review result and merge with goat2

- Astra 6.3 confirmation (continueFrom, high/default): PASS, round-2 P1 CLOSED, no P0/P1 left. Rounds: plan 2 (FAIL 3 P1 ->
  PASS), code 2 + confirmation (FAIL 1 P1 / 6 P2 / 2 P3 -> FAIL 1 new P1 -> PASS). All P2/P3 were fixed in this PR.
- `origin/goat2` moved while this lane ran (#6227 direct hints, #6243 L2-CD-core sleep/outbox). Merged once (no rebase):
  `svc/mod.rs` keeps L2-CD's shared helpers and declares both lanes' modules (its "pure logic" sentence now scoped to
  `sleep` and `outbox`); `Cargo.toml` keeps both lanes' dependencies (`aes-gcm` shared, `p256` from L2-CD); `Cargo.lock`
  taken from goat2 with only this branch's edges added (6 lines). After the merge: `cargo test --locked -p
  goat2-mobile-transport` all green (lib 133 including L2-CD's), clippy, fmt, `goat2-client-ffi` check.
- Follow-up (P3, not in this PR): `svc/mod.rs` (L2-CD) and this lane each have a small zeroizing-JSON helper, an object-only
  decoder and an HKDF-SHA256; a later cleanup can fold `to_zeroizing_json`/`json_object`/`SecretString` and the room's HKDF
  into the shared ones.

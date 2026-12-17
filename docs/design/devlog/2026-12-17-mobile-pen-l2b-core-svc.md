# Mobile Go to Rust Phase 2 L2-B-core: v2 tunnel, HTTP pool, owner generations, media proxy

## Goal
Phase 2 of removing Go from the mobile Pen stack, slice L2-B-core: the pure Rust core of the phone's HTTP side of Pen,
ported from the Go oracle and proven against a real relay. Four modules under
`crates/goat2-mobile-transport/src/svc/`:

1. `tunnel_v2.rs`: the relay's multiplexed client tunnel (`GET /v2/tunnel/<nodeId>`) with automatic fallback to a
   `/v1/client/<nodeId>` socket when the relay answers 404 (switch off), sleep-gap and staleness retirement.
2. `http_pool.rs`: per-(phone key, node, service, owner generation) HTTP/1.1 keep-alive pool over Pen byte streams: at
   most 2 live, 1 idle, 30 s idle TTL, 250 ms busy grace, cancellation, background close that still counts toward the
   cap, eviction epoch; plus `fetch_to_sink` with the same sink/`.etag` sidecar layout as the Go path, so the app's
   media and voice cache files stay valid across the switch.
3. `owner_gen.rs`: single owner generation fence (monotonic per owner name; a retired generation's request, dial,
   hand-over, idle reuse, media route and close can never touch a newer generation's work).
4. `media_proxy.rs`: loopback HTTP/1.1 Range proxy on `127.0.0.1:0` for native players, capability URL
   `/m/<token>/<routeId>/<file>` with a 32-byte CSPRNG token and 16-byte route ids, constant-time token check,
   secrets in `Zeroizing` and never in `Debug` or errors, Range/If-Range forwarding and streaming.

No UniFFI surface and no app change in this slice: the FFI wiring (replacing Go `FetchToSink`/`MediaProxy` behind the
native module) is a later L2-B slice. Users see no change yet.

## Baseline & Audit Evidence
Baseline: origin/goat2 9c6d9c4d62 (2026-12-17). Inferred from reading code at that commit:

- Go oracle, HTTP tunnel: `apps/mobile/modules/goat-pen/go/http_tunnel.go` (FetchToSink/FetchToSinkResume/Upload*,
  header/path validation, forbidden request headers, 64 KiB error body, ETag sidecar, Content-Range resume, keepAfter).
- Go oracle, pool + owners: `apps/mobile/modules/goat-pen/go/session_pool.go` (maxLive 2, maxIdle 1, idle 30 s, busy
  grace 250 ms, sleep gap 2 s, close-idle wait 1 s, epoch eviction, owner key suffix, sweepOwner, retry rules: GET/HEAD
  retried once on a reused session that died before any response byte; uploads only when nothing was written).
- Go oracle, media proxy: `apps/mobile/modules/goat-pen/go/media_proxy.go` (64 routes LRU with dedup key, 2 streams,
  32 KiB chunks, 20 s dial, 30 s idle, 30 min max, header allowlist, 410 for retired owner, enrol-before-wait).
- Go oracle, v2 tunnel client: `pen/internal/relay/tunnel.go` (probe with ping/pong, 404 or other 4xx except
  401/403/429 marks unsupported for 1 h, unreachable retries after PingInterval, stale after PingInterval+15 s, sleep gap
  2 s, idle close 30 s, write timeout 10 s, SID allocation skipping 0 and live, up to 3 open attempts then socket).
- Contract: `pen/protocol/CONTRACT.md` "Multiplexed tunnel (v2)", "Uplink authentication", "Client sessions".
- Relay switch: `pen/internal/cli/relaycmd.go` `--enable-v2-tunnel` (default off, 404).
- Rust today: `pen/wire.rs` already has `MuxFrame`, `RelayAckTracker`, `websocket_url`, `close_code`,
  `effective_relay_close_code`; `pen/client.rs` `dial_outer_ws`/`OuterLink` are private and owned by another lane, so
  `svc` carries its own small WS client for tunnel and v1 sockets (same caps: 1 MiB message, ping 30 s, acks 64 KiB).
- hyper 1.13.0, hyper-util 0.1.21, http-body-util 0.1.5 are already in `Cargo.lock` (via other crates); `subtle` 2.6.1
  is already in this crate's graph.

## Plan

### Module boundaries (all in `goat2-mobile-transport`, layer 0, no workspace deps)
- `svc/mod.rs`: `pub mod`s, `SvcClock` (monotonic + wall reading, injectable; `SystemSvcClock`), shared
  `ct_eq` via `subtle`, `BoxFuture`, the `PoolIo` trait (`AsyncRead + AsyncWrite + Send + Unpin`, `idle_ok()`).
- `svc/tunnel_v2.rs`: `Tunnels` (Arc), `TunnelConfig`, `RelayConn { Tunnel(TunnelStream) | Socket(ClientSocket) }`
  with `send`/`recv`/`close`, `RelayConnIo` (byte-stream adapter: one flush = one message, <= 1 MiB - header),
  `TunnelError`, `ProbeOutcome`.
  - `dial(relay, node, control)`: supported relay -> tunnel session (up to 3 opens) else v1 socket; unknown relay -> v1
    socket now + one background probe (Go parity: no dial is slowed). `probe()` is public so callers/tests can learn
    support before dialing.
  - Probe: upgrade + `ping` -> `pong` within ProbeTimeout (15 s default). 404 / other 4xx except 401/403/429 ->
    unsupported for 1 h; upgrade without pong -> unsupported 1 h; 4404 close -> offline (not unsupported); unreachable ->
    retry after 30 s.
  - Tunnel socket: one reader and one writer task; writer sends `ping` every 30 s and acks every 64 KiB received;
    each write bounded by 10 s, a stalled write fails every session with 4408; protocol violations (OPEN/reserved from
    relay, malformed) end the tunnel 4402; per-session inbox bounded (1 MiB until the caller raises it to 16 MiB after confirmation; overflow closes that session 4408).
  - Retire/stale/sleep: `retire()` (network change, resume) stops new sessions, the tunnel ends with its last session.
    `open` refuses a tunnel with no inbound for 45 s or whose wall-minus-monotonic gap since last inbound > 2 s (device
    slept): it retires it and opens a fresh one; existing sessions keep running until they end.
  - Idle close 30 s after the last session; a 0 SID, duplicate SID never sent.
  - No entitlement header (phone dials never send one, as today).
- `svc/http_pool.rs`: `HttpPool` (Arc) over a `PoolDialer` (`dial(PoolTarget, DialFence) -> BoxFuture<Result<Box<dyn
  PoolIo>, PoolError>>`); hyper `client::conn::http1` per session over a counting IO wrapper.
  - Key = phone key id | node id | node noise pub | service [| owner name | generation].
  - acquire: newest fresh idle, else waiter; one dial in flight per key; dial when nothing is live or a waiter waited out
    the busy grace (250 ms) and live < 2; dial failure answers every waiter when nothing is live, else only urgent ones.
  - Release: kept only when the exchange read its whole body, keep-alive allowed (not HEAD/204/304/close, delimited
    body), not timed out/cancelled, epoch and generation current, stream healthy; else closed in a background task that
    keeps the slot counted until close returns (never more than 2 open, closing included).
  - Idle: at most 1, 30 s by both monotonic and wall clocks, wall-minus-mono gap > 2 s drops it (device slept).
  - `evict()` bumps the epoch, cancels setup of in-flight dials, closes idle sessions; `close_idle_for_node` (waits up
    to 1 s) for dials that need a phone slot.
  - Exchange: `request(target, owner: Option<OwnerTag>, PoolRequest, CancelToken)` -> `PooledResponse` with a
    streaming body; the session returns to the pool when the body hits EOF, and is closed when the body is dropped early.
    Retry once on a fresh dial: GET or HEAD on a reused session that failed before any response byte; any
    request hyper hands back unsent; never after a timeout or cancellation.
  - `fetch_to_sink` / `upload`: Go-equivalent validation (path, header names/values, forbidden headers, timeouts 1..120 s,
    idle-progress timeout, 30 min cap, maxBytes <= 256 MiB, upload <= 128 MiB, upload response <= 8 MiB), atomic temp
    `.pen-fetch-*` + rename, error bodies <= 64 KiB, keepPartial with strong ETag sidecar `<sink>.etag`, appendOn206
    with ETag + Content-Range start check, truncate on overflow.
- `svc/owner_gen.rs`: `OwnerRegistry` (Arc): max 16 owners, max 256 tagged ops per owner, name 1..128 printable ASCII.
  `generation(name)` (0 = refused), `commit_retirement(name)` (atomic increment), `tag(name, gen) -> OwnerTag` guard
  (refused when not current, over cap), `OwnerTag::is_current()`, `sweep(name, below)` cancels tagged ops (their
  CancelToken) and calls registered sweepers (pool, media proxies, held weakly).
- `svc/media_proxy.rs`: `MediaProxy::start(upstream: Arc<dyn MediaUpstream>, owners, MediaProxyConfig)` on tokio
  `TcpListener 127.0.0.1:0` with hyper `server::conn::http1` (header read timeout 10 s, keep-alive).
  - URL `http://127.0.0.1:<port>/m/<token43>/<route22>/<file>`. Request checks, in order: method GET/HEAD (405 + Allow);
    path shape (404); token `ct_eq` (403); exactly one `Host` header equal to `127.0.0.1:<port>` (403, against DNS
    rebinding); unknown route (404); retired route (410). Range/If-Range forwarded only when <= 256 bytes and Range
    starts `bytes=`; nothing else forwarded.
  - 64 routes LRU with dedup key (owner, gen, phone key, node, node pub, service, path); 2 concurrent streams
    (semaphore); request enrolled before it waits for a slot so a sweep cancels it; owner re-checked after the slot and
    right before the upstream request; 30 s idle-progress, 30 min cap; response header allowlist (Content-Type/Length/
    Range, Accept-Ranges, Cache-Control, X-Content-Type-Options, ETag, Last-Modified) plus
    `Cache-Control: no-store` only when upstream sent none; body streamed chunk by chunk.
  - `PoolUpstream` adapter (`MediaUpstream` over `HttpPool`, `Connection: close` like Go, after
    `close_idle_for_node`).
  - Secrets: token and route ids in `Zeroizing<String>`; `Debug` prints only the port; errors never carry URLs.

### Cargo
`hyper = { version = "1.13", default-features = false, features = ["client", "server", "http1"] }`,
`hyper-util = { version = "0.1.21", default-features = false, features = ["tokio"] }`,
`http-body-util = "0.1.5"`, `subtle = "2.6"`; same versions as the lockfile. `check-apple-deps.sh` must still pass
on aarch64-apple-ios, -ios-sim, -darwin (none of these pull ring/aws-lc/quinn).

### Tests (failure first)
- Unit (in modules): tunnel SID allocation, stale/sleep-gap refusal with an injected clock, probe classification of 404 /
  401 / 429; pool limits (third request waits, 2 live max, 1 idle max, 30 s TTL by both clocks, sleep gap drop, busy grace
  second dial, dial failure fan-out, evict epoch, retry rules) with an in-memory dialer serving HTTP via hyper server over
  `tokio::io::duplex`; owner gen (monotonic, cap 16/256, stale tag refused, sweep cancels only older gens, stale close
  cannot release into the new generation's pool); media proxy (token mismatch 403, wrong Host 403, bad method 405,
  unknown 404, retired 410, Range 206 passthrough, header allowlist, Debug has no token); fetch_to_sink sidecar layout.
- Real-server gate `tests/svc_l2b_relay_interop.rs` (unix): build `goat2-pen` from `pen/` once into
  `CARGO_TARGET_TMPDIR`, run `goat2-pen relay serve --plain --listen 127.0.0.1:0` twice (with and without
  `--enable-v2-tunnel`) from a scrubbed environment, wait for the "relay listening on" line (bounded 10 s) before any
  scenario deadline. A Rust test node authenticates a real uplink (Ed25519 challenge) and serves HTTP/1.1 with Range on
  each relay session. Scenarios: ON: probe supported, sessions ride one tunnel (one WS upgrade for many sessions), GET
  and Range over tunnel; OFF: probe 404 -> unsupported, dial falls back to v1 and works; pool over real relay holds 2 live
  / 1 idle and drops idle after TTL (injected short TTL); owner retirement blocks a stale generation and its sweep closes
  its idle session; media proxy over the real relay: bad token 403, good token + Range 206 streams the right bytes.
- Gates: `cargo test --locked -p goat2-mobile-transport`, `cargo clippy -p goat2-mobile-transport --all-targets -- -D
  warnings`, `cargo fmt --check`, `check-apple-deps.sh`, `check-layers.py` (manifests), `pnpm check:ratchets`,
  `check:discipline`, `git diff --check`; the relay interop test 20 runs under CPU load on this Linux lane machine.

### Files
- `crates/goat2-mobile-transport/src/svc/{mod.rs,tunnel_v2.rs,http_pool.rs,owner_gen.rs,media_proxy.rs}` (new)
- `crates/goat2-mobile-transport/src/lib.rs` (`pub mod svc;`)
- `crates/goat2-mobile-transport/Cargo.toml`, `Cargo.lock`
- `crates/goat2-mobile-transport/tests/svc_l2b_relay_interop.rs` (new)
- this devlog

## Decisions
- 2026-12-17 lead: `svc` has its own WS client: `pen/client.rs` belongs to another open PR and its link type is private.
  Wiring the tunnel into the PathRace dial is a follow-up in the lane that owns `client.rs`.
- 2026-12-17 lead: "voice cache compatible" is read as: the Rust fetch writes the same sink, temp and `.etag` sidecar
  files with the same commit rules as Go, so caches written by either path resume under the other.
- 2026-12-17 lead: media proxy answers a wrong token with 403 (Go: 404), and checks `Host`, per the slice brief.
- 2026-12-17 lead: the test node is Rust (raw HTTP on relay sessions, no Noise): it proves tunnel, fallback, pool and proxy
  against the real relay; Noise over these sessions is already proven by the L1-D harness.

- 2026-12-17 Astra 6.3 plan review round 1 (FAIL, 4 P1) and the amendments now part of the plan:
  - P1 receive queue (CONTRACT.md "Receive queue", `pen/internal/relay/conn.go:47-68`): every tunnel session and v1
    socket inbox starts at 1 MiB; `RelayConn::set_queue_limit` lets the caller raise it to 16 MiB after its handshake
    confirms (kind 0x04 keeps 1 MiB). Overflow closes only that session (tunnel: CLOSE 4408 on its SID; socket: 4408).
  - P1 retry (`http_tunnel.go:914-917`, `session_pool.go:764-768`): a request is retried once on a fresh dial only when
    (a) it is GET or HEAD, on a reused session, and no response byte arrived, or (b) hyper hands the request back unsent
    (never written). Never after a timeout or cancellation, never PUT/POST/PATCH after a write was attempted.
  - P1 owner fences (`session_pool.go:157-168,403-425,733-755,925-933`, `media_proxy.go:159-178`): the generation is
    checked under the pool lock at acquire; after every wait (acquire hand-over, busy grace, idle-close wait); in the
    dialer right before the network and again before the session is handed out (`DialFence::is_canceled`); right before
    the first byte of every attempt including the retry; a dial that completes for a retired generation is closed and
    never handed over or kept idle. The `OwnerTag` (and its op registration) lives in the `PooledResponse` body until
    EOF or drop, so a sweep cancels a body still streaming.
  - P1 media proxy cancellation (`media_proxy.go:395-411,530-552`, `owner_retire_test.go:638-703`): each player
    connection runs under its own cancel; a request's enrolment, its stream permit and its cancel hook live in the
    response body object, so they are released when the body ends or is dropped. Sweep, `unregister_route` (cancels that
    route's streams) and `shutdown` cancel the request, which drops the hyper connection future: the socket closes and a
    write blocked on a player that stopped reading ends at once. Port of the Go test: two non-reading players of a
    retired owner hold both slots; after the sweep an untagged route still plays.
  - P2 taken: tunnel tests for an upgrade shared by several dials whose creator is cancelled (others still get the
    tunnel), orphan tunnel idle close, a 404 after cached support (falls back to v1 and marks unsupported), and v1/v2
    upgrade counters (`Tunnels::stats`) so the ON/OFF gate counts real sockets. Pool tests for a hand-over to a waiter
    cancelled at that moment (session goes back to idle), a close that stalls (slot stays counted until it returns), stray
    bytes on an idle session (dropped, never read as the next response) and an eviction that lands during a dial. Proxy:
    route paths validated like requests; file names sanitized (Go `sanitizeProxyFileName`); `Host` must be exactly one
    header equal to `127.0.0.1:<port>`; tests prove rejected requests cause zero upstream dials, no error or `Debug`
    output contains the token or a route id, and the first body bytes reach the player before the upstream ends.

- 2026-12-17 Astra 6.3 plan review round 2 (FAIL, 1 P1): an owner retired during the handshake could still send the
  Noise confirmation, which opens the session at the node (CONTRACT.md "Sessions"), before the pool's hand-over check.
  Amendment: the `PoolDialer` contract requires the dialer to call `DialFence::is_canceled()` synchronously right before
  it sends the confirmation (and right before the network), as Go's `ownerDialFence` is a `mobile.DialCancellation`
  checked at confirmation (`session_pool.go:925-933`, `pen/mobile/mobile.go:365-377`). The fence reads the owner's
  atomic generation and needs no sweep. Test: a staged dialer (connect, verify, confirm) whose retirement is committed
  after verify and before confirm makes zero confirmation writes, and the pool hands nothing over and keeps nothing idle.
  The production dialer over `pen/client.rs` is wired in the FFI slice and must honour the same contract.

- 2026-12-17 Astra 6.3 plan review round 3: APPROVE, 0 P0 / 0 P1.
- 2026-12-18 lead: `PoolIo` carries no `idle_ok`: hyper's HTTP/1.1 client already ends an idle connection that receives a
  stray byte or EOF, and the pool's counting wrapper records the stream's end; health = connection open, not finished,
  stream not ended.
- 2026-12-18 lead: `http_pool.rs` and `tunnel_v2.rs` split into `http_pool/{conn,http_tunnel}.rs` and `tunnel_v2/{link,conn}.rs`
  (ratchet: no new production Rust file over 1000 lines, no new production `expect`).
- 2026-12-18 test worker (Astra 6.3) found 3 bugs, fixed by the lead with its tests kept as regressions: a session handed
  to a request cancelled at that moment was closed instead of kept (`canceled_at_handover_preserves_the_unused_session`);
  a Range without a dash was forwarded (`malformed_byte_range_without_a_dash_never_reaches_upstream`); a Content-Range
  with a multibyte character panicked on a byte slice (`malformed_content_range_unit_is_a_resume_error`).

- 2026-12-18 Astra 6.3 code review round 1 (FAIL, 6 P1) and the fixes (da38f51a98, f0c6b9082e), each with a regression
  that failed on 367ae8cef8 and passes now (`tests/svc_l2b_review_regressions.rs`, `tunnel_v2/link.rs` unit tests,
  `svc_l2b_relay_interop::sessions_dropped_right_after_open_are_closed_at_the_node`):
  - P1 a request future dropped before its response (a fetch timeout) leaked its pool slot: sessions out of the pool are
    leases that release on drop, hand-overs carry leases, idle closes run detached and always give their slot back.
  - P1 hyper writes the request on its own task, after the pool's last check: the owner fence is now checked by the
    stream itself before the first byte of each request, on every poll until a byte went out.
  - P1 a dropped tunnel session's CLOSE could overtake its OPEN (the relay ignores it, the node keeps the session): every
    frame of a socket goes through one FIFO; session data waits for a 1 MiB write window; closing never awaits.
  - P1 the media proxy's time cap lived in the body, which a player that stopped reading never polls: a request watchdog
    from enrolment cancels it (dropping the player's connection) at the cap or after 30 s without progress.
  - P1 empty messages were free in a receive queue and control text was queued without bound: every message costs its
    length plus 64 bytes, an overflow drops the backlog at once (4408), control text is coalesced.
  - P1 40 000 header entries panicked `HeaderMap::insert`: headers JSON <= 64 KiB and <= 100 entries, `try_insert`.
  - P2 taken: the probe runs in its own task; only the exact text `pong` counts; a queued close is flushed (bounded) when
    the socket stops; a 4408 setup failure after an eviction is redialed.

- 2026-12-18 Astra 6.3 code review round 2 (FAIL, 1 P1): the lease fallback for a thread without a runtime gave the
  slot back before the session was torn down (a synchronous `evict` from a plain thread left sessions closing while
  `live` read 0). Fix (90862e2383): a session captures its runtime when it starts; every close is scheduled there and
  returns the slot only after teardown (an aborted connection is awaited); a key's dials and idle timers run on the
  runtime captured by its first request. Regression `an_eviction_from_a_plain_thread_keeps_the_slot_until_the_close_returns`.
  P2s taken: the proxy's idle limit counts from the response head and each chunk (regression
  `the_idle_limit_counts_from_the_last_progress_not_from_enrolment`); each queued tunnel frame costs its length plus 64
  bytes of the write window; a tunnel carries at most 256 sessions (the relay's default cap).
- 2026-12-18 Astra 6.3 code review round 3: APPROVE at 90862e2383, 0 P0 / 0 P1.
- 2026-12-18 lead: merged `goat2` (9fd7716d82) once to resolve the conflict with L2-CD-core (#6243), which landed its own
  `svc/mod.rs`: its module stays as it is; this slice adds its four modules there and keeps its shared pieces in
  `svc/common.rs`. `Cargo.lock` taken from `goat2` plus this slice's four dependencies.

- 2026-12-18 lead (origin request): merged `goat2` 6a53288886 (L2-A-core #6251, web first-frame bundle fix #6256) with a
  plain merge. `svc/mod.rs` keeps every lane's modules and docs (L2-A pairing/login/room/push, L2-B, L2-CD); hyper takes
  the union of features (`client`, `server`, `http1`); `Cargo.lock` from `goat2` plus `subtle`.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| (this lane's branch) | L2-B-core lead | svc core | see PR |

## Verification Proofs
Observed on this lane machine (Linux) at b5028c1f54 (this slice merged with `goat2` 9fd7716d82):
- `cargo test --locked -p goat2-mobile-transport`: every suite ok (lib 76 incl. this slice's 8 and L2-CD's,
  `svc_l2b_relay_interop` 8, `svc_l2b_pool` 18, `svc_l2b_media_proxy` 6, `svc_l2b_review_regressions` 7, L2-CD and
  older suites unchanged).
- `svc_l2b_relay_interop` runs a real `goat2-pen relay serve --plain` built from this checkout, with and without
  `--enable-v2-tunnel`, and a Rust node on a real uplink: v2 sessions share one tunnel, a background probe moves dials
  from v1 to the tunnel, the switch off answers 404 and every dial falls back to v1, a 404 after cached support falls
  back, a sleep gap or `retire` opens a fresh tunnel, dropped sessions close at the node, the pool keeps 2 live / 1
  idle and drops idle sessions past 30 s or across a sleep, a retired owner generation gets no session and its idle one
  is closed by the sweep, the media proxy refuses a wrong token (403, no upstream call) and streams Range 206 bytes.
- Load: the relay gate 20 runs in a row with `RUST_TEST_THREADS=4` and 16 busy loops (one per core) at 38b3cfa645,
  f0c6b9082e, 90862e2383 and b5028c1f54: 20/20 pass each time (23-24 s); no relay process left.
- Mutation checks (each reverted, each turned its relay test red): no 404 fallback; `POOL_MAX_LIVE` 3; no sleep-gap
  check; no token check; no response header allowlist; sweep keeping idle sessions. Every review regression failed on
  the code before its fix (stash of the fix, same test).
- `cargo clippy -p goat2-mobile-transport --all-targets -- -D warnings`: ok. `cargo fmt --all --check`: ok.
  `git diff --check origin/goat2 HEAD`: ok.
- `apps/mobile/modules/goat-pen-rs/scripts/check-apple-deps.sh`: ok on aarch64-apple-ios, -ios-sim, -darwin.
- `python3 scripts/check-layers.py --manifests`: ok, 0 violations. `node scripts/check-ratchets.ts`: pass.
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- NOT RUN: Apple and Android builds of the library (no FFI change; dependency graph checked); iOS/Android device or
  simulator (no app change); Windows; CI (no labels added, per the lane brief).

## Open Gaps
- FFI wiring and the app switch from the Go `FetchToSink`/`MediaProxy` to this core (later L2-B slice), including the
  production `PoolDialer` over `pen/client.rs`, which must call `DialFence::is_canceled()` right before the network and
  right before the Noise confirmation.
- Tunnels in the PathRace dial (owner of `pen/client.rs`): today `Tunnels::dial` is standalone.
- Plan-review P2 left open: no test yet for an upgrade shared by several dials whose creator is cancelled (the code keeps
  the upgrade independent of the creating dial, `tunnel_v2.rs` `open`).

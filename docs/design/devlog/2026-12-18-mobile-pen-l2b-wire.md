# Mobile Go to Rust Phase 2 L2-B-wire: HTTP tunnel, pool, owner generations and media proxy behind GoatPenRs.HttpMedia

## Goal
Wire the L2-B-core Rust services (`crates/goat2-mobile-transport/src/svc/{http_pool,owner_gen,media_proxy}.rs`, see
[2026-12-17-mobile-pen-l2b-core-svc.md](./2026-12-17-mobile-pen-l2b-core-svc.md)) through UniFFI into the
`GoatPenRs.HttpMedia` class (Swift and Kotlin, `version() = 1`) and route the app's Pen HTTP calls
(`apps/mobile/src/connection/penHttpTunnel.ts`: bulk `fetchToSink`, `upload`, the loopback media proxy, owner
generations and eviction) through the `httpMedia` group of `apps/mobile/src/lib/penServicesSwitch.ts` (L2-S,
[2026-12-17-mobile-pen-services-switch.md](./2026-12-17-mobile-pen-services-switch.md)). Default stays Go: nothing changes
for users until the group is configured `rust`. With the group on `rust` and a binary at version 1, HTTP and media run
without a Go call.

Classification: C4 (new native surface, owner retirement of signed-out keys, persisted switch rules, secrets in transit).

## Baseline & Audit Evidence
Baseline `origin/goat2` 6c942b38b8 (L2-S #6253 and L2-B-core #6254 landed). Read at that commit:

- JS call sites: every native HTTP call of the app is in `apps/mobile/src/connection/penHttpTunnel.ts` through
  `Pen` (`@goat/mobile-pen-native`): `fetchToSink` (777, 1250), `upload` (825, 864), `registerMediaProxyRoute` and
  `isMediaProxyAvailable` (1605-1611), `cancelOpen` (630, 657, 771), `penOwnerGeneration` (585),
  `commitPenOwnerRetirement`/`sweepPenOwner` (346-350), `evictPenTunnelSessions` (396). No other app file calls them
  (`rg` over `apps/mobile/src`).
- Go native wrappers (`apps/mobile/modules/goat-pen/ios/GoatPenModule.swift:532-642`, Android `GoatPenModule.kt:530-600`):
  per-request op registered by `requestId` (cancel), `file://` sink/source paths converted to paths, headers as JSON,
  owner tag set right before the call, results `{status, headers, contentType, bytesWritten|body}`.
- Rust core API: `HttpPool::{new, request, fetch_to_sink, upload, evict}`, `PoolDialer` + `DialFence` (contract: check
  `is_canceled()` right before the network and right before the Noise confirmation; `svc/http_pool.rs:143-180`),
  `OwnerRegistry::{generation, commit_retirement, tag, sweep}`, `MediaProxy::{start, register_route, unregister_route,
  shutdown}` with `PoolUpstream`.
- Rust dial: `pen/client.rs` `dial_session` (PathRace over direct and relay, Noise IK, `canceled_flag` read right before
  `pending.confirm()` and after the confirmation write, `client.rs:1447-1488`), `splice_pen_stream` -> `PenIo`
  (`AsyncRead + AsyncWrite`), `PenIdentity::from_phone_noise_key`. `pen_transport_ffi.rs` is the model for the FFI
  rules (sync exports only, `catch_unwind`, no lock across a foreign callback, own lazy tokio runtime).
- Direct hints: `PenDirectHintCache::{dial_token, shared_hints}` are public; the native hint provider is claimed by Rust or
  Go at launch (`GoatPenRustHintProvider`).
- Switch: `beginPenServiceOperation("httpMedia")` / `settlePenServiceOperation`; `version()` read only for groups configured
  `rust`; a stale settle means the result must be dropped.
- Native group files exist with `version() = 0` and are module extensions; Expo 58 `Class` supports
  `StaticAsyncFunction` with a trailing `Promise` on both platforms (`ClassComponentBuilder.kt:387`,
  `StaticFunctionDefinition.swift:16`, inherits `AsyncFunctionDefinition` `takesPromise`).

## Plan

### 1. Rust FFI: `crates/goat2-client-ffi/src/pen_http_media_ffi.rs` (+ `pen_http_media_ffi/dialer.rs` if over 1000 lines)
One UniFFI object per process, `PenHttpMedia`, owning a lazy 2-worker tokio runtime (`goat-pen-http`), one
`OwnerRegistry`, one `HttpPool` over the production dialer, and a `MediaProxy` started on first route.

- Constructors `new(config)` and `new_with_direct_hint_cache(config, cache)`; `PenHttpMediaConfig { channel, pq_mode,
  allow_loopback_direct, enforce_relay_allowlist }`.
- Request methods take one JSON string and a one-shot completion, and return at once (no async UniFFI export):
  `fetch_to_sink(request_json, completion)`, `upload(request_json, completion)`,
  `register_media_proxy_route(request_json, completion)`. JSON shape = the Go options JS already builds (`requestId,
  noiseKey, nodeId, noisePub, relays, direct?, service, timeoutMs, owner?, ownerGen?, method?, path, headers?,
  sinkPath, maxBytes?, keepPartial?, appendOn206?, sourcePath?, bodyBase64?, bodyText?`). Rust parses it (`file://`
  URIs percent-decoded to paths, headers object -> the pool's headers JSON), zeroizes the request text and the key.
  A malformed request, a duplicate `requestId`, a refused owner tag or a shut-down service is a synchronous
  `PenHttpMediaError` and the completion is never called; otherwise the completion is called exactly once, from a
  runtime thread with no Rust lock held: `on_success(result_json)` (`{status, headers, contentType, bytesWritten}`,
  `{status, headers, contentType, body}`, or `{url}`) or `on_failure(PenHttpFailure { kind, close_code, message })`
  with kinds `invalid, retired, owner_busy, canceled, timeout, dial, http, too_large, io, resume, internal`.
  `internal` = a panic caught in an export or a task, or a runtime that could not start; JS treats it as `fatal`.
- `cancel(request_id) -> bool`, `unregister_media_proxy_route(url)`, `evict() -> u32` (pool eviction),
  `owner_generation(name) -> u64`, `commit_owner_retirement(name) -> u64`, `sweep_owner(name, below) -> u32`,
  `shutdown()`. All synchronous, no network wait.
- Production `PoolDialer`: a bounded table (64 entries, least recently used dropped) from the pool key
  (phone pub | node | node pub | service) to the latest dial context of a request (`PenIdentity` from the phone noise
  key, relays, direct, timeout), refreshed by every request before it enters the pool. `dial` builds
  `PenDialOptions` (`ask_refusal` and `offer_rekey` as `pen_transport_ffi`), reads cached hints when Rust owns the hint
  store (`dial_token` + `shared_hints`, read only), runs `dial_session` with its own `Notify` + `canceled_flag`, and
  returns `splice_pen_stream(link, session).0` as `Box<dyn PoolIo>`.
- Owner fence at the confirmation without editing `pen/client.rs` (another lane owns it): every dial registers its
  `(owner fence, canceled_flag, Notify)` in a dial table under one mutex and is refused there when
  `fence.is_canceled()`; `commit_owner_retirement` takes the same mutex, sets the flag and notifies every registered
  dial of that owner, then commits the registry's increment, then releases. So a dial reaching `client.rs`'s pre-confirm
  flag check after the commit always sees it set; the pool's own fence closes anything that still slipped through.
  Pool cancellation (eviction, sweep) reaches the flag through a watcher on `DialFence::canceled()`.
- Request ops: one `Cancel` per `requestId` in an op table (removed on completion); the owner `OwnerTag` is taken
  synchronously before spawning; the task is `catch_unwind`; `shutdown` cancels every op, shuts the proxy down and evicts.

### 2. Bindings
`lib.rs`: `mod pen_http_media_ffi; pub use pen_http_media_ffi::*;` (one line each, beside the other modules). Bindings are
generated, never committed (`generate-bindings.sh`); `--check` must stay deterministic.

### 3. Native group files (only `GoatPenRs+HttpMedia.swift`, `GoatPenRsHttpMedia.kt`)
`rustVersion = 1`. A process-wide holder creates one `PenHttpMedia` lazily (channel from the bundle/package id like
the module, hint cache when `PenDirectHintOwnership.shared.rustProvider` is the Rust provider). Static functions,
pass-through only: `version()`, `fetchToSink(json, promise)`, `upload(json, promise)`,
`registerMediaProxyRoute(json, promise)`, `unregisterMediaProxyRoute(url)`, `cancel(requestId)`, `evict()`,
`ownerGeneration(name)`, `commitOwnerRetirement(name)`, `sweepOwner(name, below)`. A completion object resolves the
promise with the result JSON or rejects with code `ERR_PEN_HTTP_<KIND>` and the message. No module or other group file
is edited; no events.

### 4. JS routing (`apps/mobile/src/connection/`)
- New `penHttpMediaRust.ts`: the `GoatPenRs.HttpMedia` facade with the same method names `penHttpTunnel.ts` uses on
  `Pen` (`fetchToSink`, `upload`, `registerMediaProxyRoute`, `isMediaProxyAvailable`, `cancelOpen`,
  `penOwnerApisAvailable`, `penOwnerGeneration`, `commitPenOwnerRetirement`, `sweepPenOwner`,
  `evictPenTunnelSessions`), JSON in, JSON out.
- New `penHttpMediaBackend.ts`: `beginHttpMedia()` takes a ticket (`beginPenServiceOperation("httpMedia")`) and returns
  the backend native for it (Rust facade only for `backend === "rust"`); `settleHttpMedia(ticket, result)`: a backend
  success or a caller cancellation -> `ok`, a backend failure -> `error`, `ERR_PEN_HTTP_INTERNAL` or a missing Rust
  function -> `fatal` (latches the group). Owner retirement and eviction fan out to Go and, when the binary has
  `HttpMedia.version() >= 1`, to Rust (each backend has its own registry and pool; a launch may serve one group on
  both backends: Rust in the foreground activation, Go in background).
- `penHttpTunnel.ts`: the ticket is taken right before the first backend touch (the owner generation read for a
  retirable key, else right before the request), the generation is read from that ticket's backend, and the request
  goes to the same backend. N1: a settle that returns `stale` drops the result: a fetch throws
  `PenHttpStreamEvictedError` (the existing once-only retry paths of `fetchPenToSink` and `fetchPenAssetToCache`
  recompute the resume offset from the staging file), a media route registers again once on a new ticket, an upload
  rejects with `PenServiceStaleError` (resending a body is not known to be safe, as today). Cached proxy URLs record
  their backend; `resetPenHttpAfterResume` already forgets them.

## Tests (failure first)
- Rust `crates/goat2-client-ffi/tests/pen_http_media_ffi.rs` (unix), against a real `goat2-pen` relay and daemon
  (`tests/pen_go_support`, `greet` made public) with a `goat2` service that runs PENSVC/1 and then HTTP/1.1 with Range:
  fetch to sink (200, bytes), Range resume with `appendOn206` and the `.etag` sidecar, upload of bytes and of a file,
  a media route played over loopback with Range (206) and a wrong token (403), owner retirement refusing an old
  generation and its sweep cancelling a streaming fetch, `cancel(requestId)`, eviction, and a retirement committed while
  a dial is held before its handshake by `GatedProxy` (the node sees zero deliveries). Unit tests in the module:
  request parsing (`file://` decoding, refused shapes), exactly-once completion, panic -> `internal`, the dial table
  bound, retirement flagging registered dials.
- JS vitest `penHttpMediaBackend.test.ts` (+ `penHttpTunnel.test.ts` cases): Go default (Rust facade untouched);
  Rust on (every HTTP, media and owner call reaches the Rust fake, the Go fake records zero calls); `version() = 0`
  OTA fallback to Go; N1 stale fetch retried on Go, stale route re-registered, stale upload rejected; `fatal` latches
  and the next call goes to Go; retirement and eviction reach both backends.
- Kotlin: `GoatPenRsServiceGroupsTest` still passes with version 1; `:goat-pen-rs:compileDebugKotlin`.

## Gates
`cargo test --locked -p goat2-client-ffi`, `cargo clippy -p goat2-client-ffi -p goat2-mobile-transport --all-targets
--locked -- -D warnings`, `cargo fmt --all -- --check`, `generate-bindings.sh --check`, `test-kotlin-ffi.sh`, Android arm64
`:goat-pen-rs:compileDebugKotlin :goat-pen-rs:testDebugUnitTest`, mobile vitest, `pnpm --filter @goat/mobile typecheck`,
`oxlint`, `check:ratchets`, `check-discipline`, `git diff --check`, `check-apple-deps.sh`. NOT RUN by design: Swift
compile and iOS simulator (no Xcode on this Linux lane; coordinator QA).

## Decisions
- 2026-12-18 lead: relay legs keep v1 client sockets. `svc/tunnel_v2.rs` becomes reachable only when PathRace in
  `pen/client.rs` carries relay sessions over it (open gap recorded by L2-B-core, owned by the lane that owns
  `client.rs`); instantiating `Tunnels` here with no dial using it would be an unwired stub. Eviction therefore covers
  the pool only, and every relay supports v1, so HTTP and media work fully on Rust without it.
- 2026-12-18 lead: JSON across the FFI for requests and results keeps Swift and Kotlin pass-through and puts parsing in
  tested Rust; same trust as the Go options map.
- 2026-12-18 lead: one Rust service per process, like Go's `tunnelPool`; owner generations persist across JS reloads.
- 2026-12-18 Astra 6.3 plan review round 1: FAIL, 5 P1. Amendments (they replace the matching plan text above):
  - P1 fence. The dial fence is one synchronous primitive shared with `pen/client.rs`: the dial's `canceled_flag`, which
    `client.rs` reads right before `pending.confirm()` (and `bounded_dial` reads before the network). A dial registers
    `(owner name, flag, notify)` in the dialer's live-dial table under its mutex and is refused there when
    `DialFence::is_canceled()`; the owner name comes from the request's dial context (a phone key belongs to one owner:
    retirable account keys are always tagged, self-paired keys never; a new sign-in stores a new key, so a new target).
    `commit_owner_retirement` takes the same mutex, sets the flag and notifies every live dial of that owner, then commits
    the registry increment, then releases: a flag read after the commit returns is always true, with no watcher in that
    path. The watcher on `DialFence::canceled()` only carries pool cancellation (eviction, waiters gone), as Go's
    `attempt.Cancel`. Test with the real stack: a WebSocket relay proxy holds the node's handshake answer (the first
    binary relay-to-phone message) after the phone's first message went through, retirement commits with no sweep, the
    answer is released; the proxy then sees zero phone-to-relay binary messages (no confirmation), the request fails and
    the service saw no delivery. Unit test: `retire_owner` sets the flag before its commit closure runs.
  - P1 contexts. No LRU: the dial table maps a target to weak references of dial contexts; strong references live in
    each running request and in each media route (the route carries its context, so the proxy's own route LRU decides its
    life, as Go keeps identity and node with each route, `media_proxy.go:324-369`). Core change in this lane's
    `svc/media_proxy.rs`: `register_route_with_context` stores an opaque `Arc<dyn Any + Send + Sync>` with the route and
    hands it to the upstream in `UpstreamRequest::context`; the FFI upstream pins it and refreshes the table before
    `request_fresh`. Retirement purges the owner's table entries; its routes and requests go with the sweep. Tests: a route
    plays after 65 unrelated targets; after retirement with no further traffic the table holds no entry of the owner.
  - P1 N1. No await between the ticket and the dispatch on Rust: relays and the phone key are loaded first, the owner
    generation read on Rust is synchronous (`HttpMedia.ownerGeneration`, a map read), and the request is submitted in the
    same task turn. On Go the flow stays (async generation, epoch check after each await); Go tickets cannot go stale.
    Reading the key before the Rust generation is safe because `retirePenOwnerMedia` raises the JS epoch synchronously
    before any native commit, and the epoch is checked right before dispatch. Every ticket is settled exactly once.
    Cached proxy URLs record the backend and activation they were made under; both cache reads
    (`peekPenMediaStreamUrl`, `resolvePenMediaStreamUrl`) use an entry only when it matches the group's current
    activation (`null` for Go), read through a new read-only `penServiceActivation(group)` export of the switch (no state
    change). Replaced or stale registrations are never unregistered (the proxy dedups, so the newer route may share the URL).
  - P1 cleanup. Rust cleanup never constructs the service or reads `version()` outside the switch: native `started()`
    tells whether the process service exists; `commitOwnerRetirement`, `sweepOwner` and `evict` act only on an existing
    service. `retirePenOwnerMedia` attempts Go and (when started) Rust independently, validates each generation, sweeps
    each committed backend with its own generation, and rejects when any commit failed. Tests: unequal generations, one
    failed commit, a Rust service that outlived a JS reload.
  - P1 zero Go. On a Rust ticket the relay list comes from Rust's compiled channel list (`pen/wire.rs` `compiled_relays`,
    native `HttpMedia.compiledRelays()`, sync, no service needed); the secret store loads without the Go module; the Go
    module is loaded only for Go tickets and Go cleanup. Test: cold start through the public functions with the Go
    module loader trapped (any Go load or call fails the test) for fetch, upload, media route, cancel and eviction; the
    deliberate dual-backend retirement is asserted separately.
  - P2 taken: failures carry the Go codes (`ERR_PEN_REFUSED` for 4401, `ERR_PEN_OVER_CAP` for 4430, close code kept in the
    message); completions are owned by a terminal slot taken once, a foreign callback error or panic is caught and counted,
    a completion dropped undelivered (shutdown, aborted task) delivers `canceled`; shutdown is idempotent and reentrant;
    request structs have no `Debug`, serde errors are reduced to line and column, and a test proves no failure message or
    `Debug` output carries the noise key, a header value, a route token or a body. JS tests cover a stale fetch whose sink
    was completed or partly written (retry recomputes the resume offset from the staging file: exact bytes, ETag, Range),
    and a stale upload that is not sent again.
  - P2 open: LAN discovery candidates live in the Go module; the Rust HTTP dial uses the QR addresses, the Rust hint store
    (when Rust owns it) and the relays. Same as the Rust WebSocket transport today.
  - tunnel_v2 deferral accepted by the reviewer for this slice (explicit gap).
- 2026-12-18 Astra 6.3 plan review round 2: FAIL, 3 P1 (contexts and independent retirement resolved). Amendments:
  - P1 fence (kept, with the Go evidence): Go's owner fence is checked once before the network (`attempt.Dial` after
    `attemptRetired`, `go/session_pool.go:63-69`) and at the confirmation (`pathrace.WithCancellationCheck(owner.Canceled)`,
    `pen/mobile/mobile.go:318-325`); its race candidates do not check it again before their own network start, and pool
    eviction is a plain context cancel (`DialAttempt.Close`), asynchronous like the watcher here. A candidate that
    starts after retirement can at most send a first handshake message, which opens nothing at the node (CONTRACT.md
    "Sessions": the confirmation opens the session), and the flag stops it before confirming. This slice keeps exactly
    those two points; a per-candidate check would be a `pen/client.rs` change for its owning lane, not a parity gap.
  - P1 N1: `begin` can hand out a Rust ticket whose activation a re-entrant subscriber already retired
    (`penServicesSwitch.test.ts:642-657`). Rust order: ticket, synchronous Rust generation read (generation before the
    key, `svc/owner_gen.rs:3-7`), key read (await), then right before the synchronous dispatch a check that the ticket's
    activation is still `penServiceActivation("httpMedia")` and the JS epoch is unchanged. When it is not, nothing was
    sent: the ticket is settled (stale) and the operation starts once more on a new ticket (uploads included, since no
    byte left). Cache eligibility: a Rust entry only while its activation is current; a Go entry only when this launch
    put the group on Go (`penServicesLaunch().httpMedia.backend !== "rust"`), never because the activation is idle.
  - P1 eviction: `evictNativePenTunnelSessions` keeps evicting Go (pool and socket tunnels, `go/session_pool.go:83-90`)
    and also evicts Rust when its service exists. The zero-Go proof covers request dispatch only (fetch, upload, media
    route, cancel); eviction and retirement have their own dual-backend tests.
- 2026-12-18 Astra 6.3 plan review round 3: FAIL, 2 P1. Amendments:
  - P1 eviction at the confirmation: Go reads `ctx.Err()` synchronously at the confirmation (`pen/internal/pathrace/pathrace.go:28-33,480-487`),
    so pool cancellation must be visible there too. The dial's flag and wakeup are now those of a `Cancel` child of the
    pool's `DialFence` cancel (`Cancel::child` cancels children synchronously, flag before notify): core accessors
    `DialFence::cancel()` and `Cancel::{flag, notifier}` (this lane's `svc/http_pool.rs`, `svc/common.rs`), passed as
    `dial_session(.., cancel.notifier(), cancel.flag())`. Owner retirement cancels the live dials' child cancels of that
    owner, under the dial-table mutex, before the registry commit. No watcher remains.
  - P1 epoch: an owner epoch change is never retried: the ticket is settled once and the call throws
    `PenOwnerRetiredError` (`penHttpTunnel.ts:255-259`). Only an activation change before dispatch restarts the
    operation once, on a new ticket, with the original owner fence.

- 2026-12-18 Astra 6.3 plan review round 4: APPROVE at ec275e1fc4, 0 P0 / 0 P1.
- 2026-12-18 lead: `pen_http_media_ffi` is registered as `pub mod` (one line in `lib.rs`); bindings, Swift and Kotlin see
  the same exports. Rust reports a request cut by a sweep or a cancel as `retired` / `canceled` (hyper surfaces it as an
  HTTP error). The Swift and Kotlin group files hold a process-wide host and take every value as JSON text, so they carry
  no parsing.
- 2026-12-18 Astra 6.3 code review round 1 at 3dc21a2b80: FAIL, 4 P1. Fixed, each with a regression test:
  - P1 a Rust relay list read before the ticket, also on a latched or background fallback: the ticket is taken first,
    the activation is checked before the first Rust call (a ticket `begin` hands out already retired restarts once with
    nothing sent to Rust), and the relay list comes from the ticket's backend
    (`reads the relay list from the backend its ticket names`, `never calls Rust for a ticket whose activation retired
    while begin handed it out`, the latch test now checks no Rust call follows).
  - P1 a synchronous `cancel` could overtake the queued native start and be lost: Rust remembers up to 256 request ids
    cancelled before their start, and that start fails `canceled` (`a_cancel_that_overtakes_its_start_cancels_that_start_once`).
  - P1 dial contexts and live dials took the owner from the newest context of a target: contexts are keyed by target,
    owner and generation as the pool's own key, and a live dial registers the owner its `DialFence` names (core accessor
    `DialFence::owner`; `a_dial_finds_only_the_context_of_its_own_owner_generation`).
  - P1 a failed load of the Rust module counted as "no Rust service" and could skip sign-out cleanup after a JS reload:
    a load failure rejects and is not cached, so retirement fails closed (`fails the retirement closed when the Rust
    module cannot be loaded`); `penHttpTunnel.test.ts` now states its binary has no Rust module.
  - P2 taken: pool `invalid` messages keep only their first clause (`header_refusals_never_echo_a_header_name_or_value`);
    an owner retirement wins over the resume eviction for a fetch both stopped; only `ERR_PEN_HTTP_INTERNAL` and a Rust
    module that did not load are fatal.
- 2026-12-18 Astra 6.3 code review round 2 at a8e24423a4: FAIL, 2 P1 (ticket and dial owner fixes verified). Fixed:
  - P1 a cold untagged first request has no Rust service yet when its cancel overtakes the queued start, and the native
    `cancel` only looked at an existing service: `cancel` now creates the service (JS calls it only for Rust tickets), so
    Rust's early-cancel memory sees it. The Rust side is proven by `a_cancel_that_overtakes_its_start_cancels_that_start_once`;
    the native ordering itself needs a device (coordinator QA).
  - P1 Expo's `requireOptionalNativeModule` returns null for a registry error too (`expo-modules-core/src/requireNativeModule.ts:35-48`):
    cleanup uses `resolvePenHttpMediaCleanup`, which answers "absent" only when the Expo module table exists without
    GoatPenRs or HttpMedia is older than version 1, and throws when the table is missing, disagrees with the lookup, or a
    version 1 group lacks a cleanup call; retirement then fails closed (`treats Expo's null lookup as absent only when the
    module table has no GoatPenRs`).
  - Round 3 runs although the repository caps local review at two rounds: the lane brief requires 0 P0 / 0 P1.
- 2026-12-18 Astra 6.3 code review round 3 at cbbfe1f0eb: FAIL, 1 P1 (cold cancellation resolved). Expo iOS reads a
  module through a getter that returns undefined for a registered module that failed to build
  (`ExpoRuntimeInstaller.swift:58-67`, `ModuleHolder.swift:131-149`), and a group with a missing version read as absent.
  Fixed: absence needs GoatPenRs missing from the registered names (`Object.keys`), a module without HttpMedia, or an
  explicit `version() === 0`; a registered but unreadable module, a missing or invalid version, and a version 1 group
  without the cleanup calls throw (`treats Rust HTTP as absent only when the binary certainly has none`). The resume
  eviction test no longer reads the wall clock (discipline).
- 2026-12-18 Astra 6.3 code review round 4 at 672ac7f493: APPROVE, 0 P0 / 0 P1.
- 2026-12-18 lead: merged `goat2` 5dceda2214 once (no rebase). Conflict in `penHttpTunnel.ts` with L1-E (#6258), which
  evicts Go only after a Go dial in this process (`penShell.goTransportUsed`): Go eviction keeps that gate, Rust eviction
  runs beside it when the Rust service exists. L1-E's Go-free shell also exposes LAN candidates, which a follow-up can
  feed into the Rust HTTP dial (see Open Gaps).

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| (this lane's branch) | L2-B-wire lead | FFI, native HttpMedia, JS routing | see PR |

## Verification Proofs
Observed on this Linux lane machine at 672ac7f493 (base `origin/goat2` 6c942b38b8) unless a line names another commit.
Re-run after the `goat2` merge at b98c3cfe6e: `cargo test --locked -p goat2-client-ffi -p goat2-mobile-transport` 363 passed,
0 failed; clippy `-D warnings` ok; `cargo fmt --check` ok; `generate-bindings.sh --check` ok; arm64 rebuild and
`./gradlew :goat-pen-rs:compileDebugKotlin :goat-pen-rs:testDebugUnitTest` BUILD SUCCESSFUL; full `pnpm --filter @goat/mobile
test` 1194 files, 11913 tests passed, 0 failed; oxlint, ratchets, discipline (0 findings), check-layers, `git diff --check`
ok. `pnpm --filter @goat/mobile typecheck` reports one error, in `src/features/goat-bot/goatBotFace3d.ts:159` (missing
`connecting` face state), from two upstream design PRs; this branch's copy of that file and of the bot-face types equals
`origin/goat2`, so the base fails the same way; every file of this slice typechecks.

- `cargo test --locked -p goat2-client-ffi -p goat2-mobile-transport`: 361 passed, 0 failed. goat2-client-ffi lib 22 incl. 14 new (request refusals carry no
  key or header value, `file://` decoding, Go error codes, panics -> `internal`, a throwing callback counted, a dropped
  runtime delivers `canceled` once, shutdown idempotent, dial-table fence order and synchronous pool cancel, contexts
  live only with their holders and retirement forgets the owner's, a dial finds only its own owner generation's context, a cancel that overtakes its start, header refusals that echo no name or value); `pen_http_media_ffi` 5 against a real `goat2-pen`
  relay and daemon: fetch, Range resume with `appendOn206` and the `.etag` sidecar, bytes and file uploads, keep-alive
  reuse; a media route plays a 206 Range after 65 unrelated targets and refuses a wrong token or Host with no upstream
  call; owner retirement purges contexts, refuses the old generation (fetch `retired`, route 410) and the sweep stops a
  streaming fetch; cancel, duplicate id, eviction, shutdown; a retirement while the node's handshake answer is held by a
  WebSocket proxy sends no confirmation and the service sees no delivery; existing suites unchanged).
  goat2-mobile-transport's suites all pass with the core accessors and the route context.
- Mutations, each reverted: retirement no longer cancelling live dials -> the handshake test fails (a confirmation went
  out); the JS dispatch-time activation check removed -> the restart-once test fails.
- Failure first: `tests/pen_http_media_ffi.rs` did not compile before the module existed; the JS routing tests against
  the base `penHttpTunnel.ts` fail 9 of 12.
- `cargo clippy -p goat2-client-ffi -p goat2-mobile-transport --all-targets --locked -- -D warnings`: ok.
  `cargo fmt --all -- --check`: ok.
- `generate-bindings.sh --check`: deterministic, Apple FFI dependency check passed, staticlib exports (44 `PenHttpMedia`
  scaffolding symbols).
- Android: `build-goat-pen-rs.sh android` (arm64-v8a, 16 KB aligned), `expo prebuild --platform android`, then
  `./gradlew :goat-pen-rs:compileDebugKotlin :goat-pen-rs:testDebugUnitTest` (at cbbfe1f0eb, the last Kotlin change): BUILD SUCCESSFUL,
  `GoatPenRsServiceGroupsTest` 4 tests, 0 failures.
- Mobile: `penHttpTunnel.rustSwitch.test.ts` 17 (relay list and Rust calls only for a Rust ticket with a current activation; a load failure, an unreadable registered module or a missing version fails sign-out cleanup closed; an owner retirement wins over the resume eviction; Go default untouched Rust; `version() 0` keeps Go; a cold start on Rust
  runs fetch, uploads, a media route and a cancel with the Go module never loaded and no Go relay call; stale fetch
  fetched again on Go; stale partial download resumed with exact bytes, Range and If-Range; stale upload not resent;
  activation moved before dispatch restarts once; an owner retirement before dispatch is never retried; stale route
  registered again and cached URLs reused only on their own activation; a Rust fault latches the group; retirement on
  both registries with their own generations, only a running Rust service, one failed commit rejects; eviction reaches
  Go always and Rust once started). `penHttpTunnel.test.ts`, `penServicesSwitch.test.ts`, `serviceGroups.test.ts`: pass.
  Full `pnpm --filter @goat/mobile test`: 1189 files passed (11864 tests), 2 failed (`composer-attachment-uploads.test.ts` 2 tests,
  `splash-screen-coordinator.test.tsx` import error), and both fail the same way at base 6c942b38b8 with this slice's
  sources reverted.
- `pnpm --filter @goat/mobile typecheck`: ok. `pnpm lint:oxlint` (connection, lib): ok. `node scripts/check-ratchets.ts`:
  pass. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings. `python3 scripts/check-layers.py --manifests`: ok.
- NOT RUN: `test-kotlin-ffi.sh` (exit 77: no `kotlinc` on this machine, a toolchain install is owner-only; the
  Gradle-cached compiler type-checked the generated bindings and harness but cannot package `-include-runtime`; the
  Gradle build above compiled the bindings with `GoatPenRsHttpMedia.kt`). Swift compile, Swift smoke test, iOS
  simulator and a Hermes call of `GoatPenRs.HttpMedia` (no Xcode here; coordinator QA). CI (no labels, per the brief).

## Open Gaps
- `tunnel_v2` in PathRace (owner of `pen/client.rs`): Rust relay legs use v1 client sockets; eviction covers the pool.
- LAN discovery candidates stay in the Go module; the Rust HTTP dial uses QR addresses, the Rust hint store when Rust owns
  it, and relays.
- Swift compile, iOS simulator and Hermes smoke of `GoatPenRs.HttpMedia` (coordinator QA).

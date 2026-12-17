# Mobile Pen Phase 2 L2-C-wire: sleep ingress v2 on Rust through UniFFI, GoatPenRs.Sleep and the services switch

## Goal

Connect the L2-CD-core sleep ingress (`crates/goat2-mobile-transport/src/svc/sleep.rs`, `svc/sleep/relay.rs`) to the
phone end to end: UniFFI (`crates/goat2-client-ffi`), the `GoatPenRs.Sleep` Expo class (Swift and Kotlin, `version() = 1`)
and a JS entry point that routes every sleep call through the `sleep` group of `apps/mobile/src/lib/penServicesSwitch.ts`.
The default stays Go (L2-S fallback). With the group configured `rust` on a binary whose `Sleep.version()` is at least 1,
a sleep handle is created, pinned, pulled, acknowledged, exported and stopped in Rust with no GoatPen call.

Classification: C4 (secret key material and Ed25519 trust pins crossing a new FFI surface, a public native contract,
relay authentication, mobile rollback invariants).

## Baseline and audit evidence

Baseline `origin/goat2` at `6c942b38b8` (2026-12-18, after #6243 L2-CD-core and #6253 L2-S).

- The app has no caller of the sleep ingress today: `rg SleepIngress apps/mobile/src` is empty. The only entry points are the
  GoatPen JS functions `apps/mobile/modules/goat-pen/index.ts:1388-1554` (create, restore, restore state, ACK version,
  export, lease duration, release lease, trusted sender, require auth, enqueue, open, drain, pull, ACK, post, seal, seal
  signed, stop) and their tests. Their native side is `apps/mobile/modules/goat-pen/go/sleep_ingress.go` (penbridge over
  `pen/mobile`), which keeps handles in a per-module map.
- Go pins by key only (`penbridge.SleepIngress.AddTrustedSender(ed25519Pub)`). The Rust core pins only by
  `(nodeId, key)` with `nodeId == node_id(key)` (`svc/sleep.rs:678`, L2-CD-core decision "a key-only trust call is not offered").
- Go does the relay HTTP itself (`pen/mobile/sleep_ingress.go:745-1010`, `sleep_ingress_ack.go:148-216`): GET
  `/v1/sleep-ingress/{deviceId}?limit=&cursor=`, POST `/v1/sleep-ingress/{deviceId}` and `.../ack`, each signed with the
  phone identity's Ed25519 key over the canonical messages (headers `X-Pen-Account-Id`, `X-Pen-Timestamp`,
  `X-Pen-Signature`, `X-Pen-Sign-Pub`; the body repeats `signPub`, `ts`, `proof`), redirects refused, pull body
  <= 4 MiB, post/ack body <= 64 KiB, error body truncated to 512 bytes, default timeout 15 s, cancelled by `Stop`.
  The base URL rule is `validSleepIngressBaseURL` = no userinfo, query or fragment, then `validPushBaseURL`.
- The Rust core has no I/O. `goat2-mobile-transport` already has an HTTPS client (`svc/login/https.rs`, L2-A-core:
  native-tls on Apple, rustls/webpki elsewhere, one connection per request, response cap, timeout, plain http only to
  loopback), used by `svc/push.rs` for the same relay with the same signed-header pattern. It is `pub(crate)`, so the
  relay client must live in that crate. `PenIdentity::from_phone_noise_key` derives the same signing key as Go
  `pen/mobile/mobile.go:67-79`. `push::push_base_url` is Go `validPushBaseURL`; `pen::login::valid_account_id` and
  `push::valid_push_device_id` are Go's validators.
- `crates/goat2-client-ffi/tests/bindgen.rs:145` requires every export to be synchronous (no `async` in Swift, no
  `suspend fun` in Kotlin). A blocking call therefore drives its future on a runtime inside the FFI call, and native
  calls it off the JS thread. Expo modules core 58.0.22 has `StaticAsyncFunction` on classes on both platforms
  (`ios/Api/Factories/StaticFunctionFactories.swift:36`, `ClassComponentBuilder.kt:334`).
- L2-S contract (`docs/design/devlog/2026-12-17-mobile-pen-services-switch.md`): a ticket is taken right before each
  dispatch and settled once; Rust only starts in the foreground; background and reload retire the activation so late
  results are `stale`; `fatal` latches the group; `version() < 1` keeps the group on Go (`native-missing`).

## Plan

### 1. Relay client in Rust (`crates/goat2-mobile-transport/src/svc/sleep/client.rs`, new; one `pub mod client;` line in `svc/sleep.rs`)

- `RelayTarget::new(base, account, device)`: Go `validSleepIngressBaseURL` (userinfo, query, fragment refused, then
  `push_base_url`), `valid_account_id`, `valid_push_device_id`. The normalized base string is the lease binding's `base`,
  so pull and ACK compare the same form; the binding's identity is the phone's Ed25519 key (all four fields).
- `pull_from_relay(queue, identity, target, cursor, limit, auto_ack, timeout, cancel)`: cursor checked like Go; refused
  before any request when the queue is stopped or no sender is pinned (`AuthNotConfigured`, a new read-only
  `SleepIngressQueue::check_relay_ready` in `relay.rs`); `limit` = `effective_pull_limit`; signs `pull_message`; GET with
  Go's headers and query (`cursor` then `limit`, form-encoded); 3xx refused; non-2xx an error; body capped at 4 MiB by the
  HTTPS client; `parse_pull_response(body, limit)` then `accept_relay_batch(binding, envelopes, now)`. With `auto_ack` it
  acknowledges the delivered items in the same call; an ACK failure keeps the items and reports `ackError` (Go
  `PullFromRelay`). Auto-ACK is at-most-once, as Go documents (`pen/mobile/sleep_ingress.go:917-922`).
- `ack_relay(queue, identity, target, digest_csv, timeout, cancel)`: `begin_ack` (whole batch checked first, no request
  when a digest's lease has another base, account, device or identity, or when nothing is left); POST `.../ack` with relay
  ids, signed `ack_message`; 200/204 -> `ticket.finish(true)`, anything else -> `finish(false)` and an error. A cancelled
  or failed request drops the ticket, which rolls back (RAII, L2-CD-core), so the items are redelivered.
- `post_sealed(identity, target, envelope, timeout, cancel)`: Go `PostSealedSleepEnvelope` (envelope length bounds, signed
  `post_message` over the envelope digest, answer <= 64 KiB). An empty 2xx body (204, empty 200) succeeds with the signing
  time; a JSON body is `{id?, queuedAtMs?}` (no other members, no trailing data); a non-empty id must be valid; a missing
  or non-positive `queuedAtMs` keeps the signing time (Go `sleep_ingress.go:833-850`).
- Errors carry the operation and the HTTP status only, never the relay's body, a URL, a header or key material
  (`svc/push.rs` rule); Go's truncated body is not kept.
- Timestamps come from the wall clock at signing; leases from the same clock. A `Cancel` (`svc::common`) races every
  request; a cancelled call returns `Stopped`.

### 2. Core additions for N1 (`svc/sleep.rs`, small)

A stale result must not lose state the core already changed (L2-S: callers drop stale results).
- `drain_reserved() -> (token, DrainResult)`: like `drain`, but the raw envelopes of the delivered items stay reserved
  under `token` (they count against the queue depth). `settle_drain(token, commit)`: commit zeroizes them; rollback puts
  them back at the front of the FIFO in their order. Rejected envelopes are dropped as today. `stop()` zeroizes
  reservations. `drain()` keeps its behavior.
- `withdraw(envelope) -> bool`: removes the newest queued copy of an envelope (used to undo a stale enqueue).

### 3. FFI (`crates/goat2-client-ffi/src/pen_sleep_ffi.rs`, new; one `mod` + `pub use` line in `lib.rs`)

- Owners: `pen_sleep_owner_open() -> u64` (monotonic, never reused) and `pen_sleep_owner_close(owner) -> u32` (stops and
  cancels every handle of the owner, returns how many). Native opens one owner per `GoatPenRsModule` instance in
  `OnCreate` and closes it in `OnDestroy`, so a JS reload (to Rust or to Go) zeroizes the old runtime's keys and aborts
  its requests at once. A create or restore under a closed owner is refused and its new queue stopped (a create in flight
  across `OnDestroy` cannot leak). At most 64 live handles per owner.
- The registry `handleId -> (owner, SleepIngressQueue, Cancel)` lives in Rust; ids are 16 random bytes base64url. The
  lock is held only to look up or insert, never across crypto or I/O.
- Synchronous exports, base64url strings and Go's JSON shapes in and out (one Rust serializer for both platforms, tested by
  cargo): `pen_sleep_ffi_version() -> u32` (1); `pen_sleep_create(owner, max_depth, max_payload) -> PenSleepCreated
  {handle_id, public_key, private_key}`; `pen_sleep_restore(owner, state_b64, max_depth, max_payload) -> PenSleepRestored
  {handle_id, public_key}` (32-byte scalar or v2 state); `pen_sleep_export_state(h)`; `pen_sleep_set_lease_duration(h, ms)`;
  `pen_sleep_release_lease(h, digest)`; `pen_sleep_pin_sender(h, node_id, sign_pub_b64)`; `pen_sleep_set_require_auth(h,
  bool)`; `pen_sleep_enqueue(h, envelope_b64)`; `pen_sleep_withdraw(h, envelope_b64) -> bool`; `pen_sleep_open(h,
  envelope_b64) -> payload_b64`; `pen_sleep_drain(h) -> PenSleepDrain {token, json}` (json = Go `{items, rejectedCount,
  lastError}`); `pen_sleep_settle_drain(h, token, commit) -> bool`; `pen_sleep_pull_json(h, noise_key_b64, base_url,
  account_id, device_id, cursor, limit, auto_ack, timeout_ms)` (Go `{items:[{id,payload,senderPub,envelopeDigest}],
  rejectedIds, rejectedCount, lastError, nextCursor, hasMore, ackedCount, ackError}`); `pen_sleep_ack(h, noise_key_b64,
  base_url, account_id, device_id, digest_csv, timeout_ms) -> u32`; `pen_sleep_post_json(noise_key_b64, base_url,
  account_id, device_id, envelope_b64, timeout_ms)` (Go `{envelopeId, statusCode, queuedAtMs}`); `pen_sleep_seal(recipient_pub_b64,
  plaintext_b64)`; `pen_sleep_seal_signed(recipient_pub_b64, noise_key_b64, plaintext_b64)`; `pen_sleep_stop(h) -> bool`.
- Pull, ACK and post build a current-thread Tokio runtime per call and `block_on` the client future, raced against the
  handle's `Cancel` (post against a cancel of the owner). No runtime outlives the call.
- `PenSleepError`: `Refused { message }` (validation, crypto, trust, lease, HTTP status, transport), `Stopped` (handle or
  owner stopped, cancelled), `UnknownHandle`, `Fatal { message }` (entropy failure, a poisoned lock, a panic caught at the
  boundary, an internal invariant). Messages carry the core's error text and HTTP status only.
- Noise keys and private scalars are decoded into `Zeroizing` buffers and dropped after use; payloads cross as base64url
  strings (the exposure Go's JSON has today).

### 4. Native (`GoatPenRs+Sleep.swift`, `GoatPenRsSleep.kt`, plus two lines in each `GoatPenRsModule`)

- `rustVersion = 1`. `GoatPenRsModule` gains one `sleepModuleCreated()` call in `OnCreate` and one `sleepModuleDestroyed()`
  call in `OnDestroy` (Swift and Kotlin; L2-S decision 6 "narrow helper"). The group file keeps
  `ObjectIdentifier(module) -> owner` (Swift, under a lock) / an identity map (Kotlin, synchronized): created inserts a new
  owner, destroyed removes it and closes it in Rust. A call whose module has no owner (after destroy) rejects with
  `ERR_PEN_SLEEP_STOPPED`; the module object is retained by the running call, so its identifier cannot be reused meanwhile.
- `StaticFunction("version")` stays synchronous. Calls that can wait on the network (pull, ACK, post) take a `Promise` and
  run on the group's own bounded I/O pool (Swift `OperationQueue`, 4 concurrent; Kotlin fixed pool of 4), like GoatPen's
  `ioQueue` / `ioExecutor` (`GoatPenModule.swift:858`, `GoatPenModule.kt:811`). Everything else (create, restore, pin,
  enqueue, open, drain, export, seal, stop) is CPU-only and runs on Expo's queue, so `stop` is never queued behind a pull and
  its cancel aborts the pull, which then rejects `ERR_PEN_SLEEP_STOPPED`.
- Errors: `Fatal`, a UniFFI internal error or panic and any unexpected throwable reject `ERR_PEN_SLEEP_FATAL`;
  `Refused` -> `ERR_PEN_SLEEP_REFUSED`, `Stopped` -> `ERR_PEN_SLEEP_STOPPED`, `UnknownHandle` -> `ERR_PEN_SLEEP_UNKNOWN_HANDLE`
  (Swift `Exception` subclasses with their `code`, Kotlin `CodedException`). No events.

### 5. JS routing (`apps/mobile/src/connection/penSleepIngress.ts`, new, + test)

The app-facing sleep API: the GoatPen sleep functions with the same names, arguments and results, except that pinning
needs the sender's nodeId: `addSleepIngressTrustedSender(handleId, ed25519Pub, nodeId)` (Go ignores the nodeId, so Go
behavior is unchanged; Rust checks it against the key). `goat-pen/index.ts` is not edited; app code imports sleep from
this module. Rules:

- Handle affinity: a handle belongs to the backend that created it (a per-runtime map). Create and restore take a ticket:
  `rust` -> `GoatPenRs.Sleep`, fallback -> GoatPen. Calls on a Go handle (or an id this runtime did not create) go to
  GoatPen with no ticket, so they never activate the Rust group.
- Calls on a Rust handle take a ticket each. `rust` -> dispatch, then settle: `ok`; `error` for `ERR_PEN_SLEEP_REFUSED`,
  `ERR_PEN_SLEEP_STOPPED`, `ERR_PEN_SLEEP_UNKNOWN_HANDLE`; `fatal` for `ERR_PEN_SLEEP_FATAL` and any other rejection. A
  `stale` or `duplicate` settlement rejects with `ERR_PEN_SLEEP_STALE` after undoing what the call changed:
  - drain: `settleDrain(token, false)` puts the envelopes back (a processed drain commits before returning the items);
  - enqueue: `withdraw(envelope)`;
  - pull: `releaseLease` for each delivered digest, so the items come back on the next pull (auto-ACK pulls are
    at-most-once, as with Go, and are not undone);
  - create/restore: `stop` on the new handle;
  - ACK, pin, require auth, lease duration, export, open, seal, post: nothing to undo (ACK consumption, setters and
    reads are idempotent on retry; a re-posted envelope has the same digest, which the replay record and the live
    lease skip).
  Undo calls are cleanup of a retired activation: they take no ticket and their errors are dropped.
- A fallback ticket on a Rust handle (background, reloading, latched, storage, exhausted) is settled at once and the call
  rejects with `ERR_PEN_SLEEP_RUST_UNAVAILABLE` (its reason attached) without touching either backend: a Rust handle's key
  and leases never move to Go. Background and reload refusals leave the handle usable on the next foreground activation.
- Latch failback: when the group latches (a `fatal` settle here, or a fallback ticket with reason `latched`), every Rust handle
  of this runtime is retired in JS and stopped in Rust; later calls on them reject `ERR_PEN_SLEEP_RUST_UNAVAILABLE`
  (`latched`), and new handles are created on Go. The exported state v2 is byte compatible with Go (L2-CD-core interop
  vectors), so a caller that persisted it restores on Go. A stale `fatal` latches nothing (L2-S).
- Teardown: `stopSleepIngress` on a Rust handle always calls `Sleep.stop` (also in the background), takes no ticket and
  has no result to retire.
- Stateless calls (seal, seal signed, post) take a ticket and run on the ticket's backend. `sleepIngressAckVersion`
  answers 2 without a native call when this launch chose Rust for the group, otherwise asks GoatPen. The legacy unbound
  `ackSleepIngressRelay` without `handleId` keeps calling GoatPen (Go always refuses it).

### 6. Tests (failure first)

- `crates/goat2-client-ffi/tests/pen_sleep_ffi.rs` (new, tests serialized on one lock because the registry is
  process-wide): lifecycle through the exports (create/restore/export round trip, Go JSON shapes, the L2-CD Go state
  restored); pin refused for a nodeId that is not the key's hash; no pin -> pull refused with zero requests; v1/v2
  open and drain; drain reservation (rollback returns the items in order, commit drops them, reserved items count against
  depth, stop zeroizes); withdraw; owners (close stops every handle and cancels a pull blocked on a silent relay, a
  create under a closed owner is refused, 64-handle cap, other owners untouched). Relay against a loopback fake relay
  (std `TcpListener`, HTTP/1.1) that checks path, query, headers and body and verifies every signature with Go's
  canonical messages under the signer of the Go conformance vector `pen/conformance-vectors/05-identity-login.json`
  `phoneFromNoiseKey` (derived independently of this code): pull leases, ACK sends relay ids and consumes, a 500 ACK
  rolls back and the item is redelivered, a cancelled ACK rolls back, concurrent ACK refused (`AckInFlight`),
  ACK with another identity, base, account or device refused with zero requests, auto-ACK, 3xx refused, oversize body
  refused, error texts carry the status and none of a relay body that echoes the request; post with 201 JSON, 204, empty
  200 and `{}`; generated Swift and Kotlin contain the sleep exports and stay synchronous.
- `crates/goat2-mobile-transport/tests/svc_l2cd_sleep.rs`: core tests for `drain_reserved`/`settle_drain` and `withdraw`.
- `apps/mobile/modules/goat-pen-rs/ios/tests/SleepSmoke.swift` (new, called from `SmokeMain.swift`, listed in
  `generate-bindings.sh`): Swift 6 against the real library: version, owner, create, seal signed to the handle, pin, open,
  drain reserve/rollback/commit, export/restore, owner close, coded errors.
- `apps/mobile/src/connection/penSleepIngress.test.ts` (new), with the real switch over an in-memory KV and fake GoatPen
  and GoatPenRs modules: (a) default: every call reaches GoatPen, GoatPenRs is never called, nothing is written;
  (b) `rust` + `version() = 1` + foreground: create, pin (nodeId forwarded), require auth, pull, ACK, export, release,
  enqueue, drain, seal, post and stop all reach `GoatPenRs.Sleep` and GoatPen records zero calls; counters `actual`/`success`
  match; (c) `version() = 0` (OTA JS on an old binary) and a missing class: Go, reason `native-missing`; (d) N1:
  background between dispatch and result -> `stale`: drain rolled back and the items returned by a drain after the next
  foreground activation, enqueue withdrawn, pull leases released, stale create stopped; a Rust-handle call while
  backgrounded is refused with no backend call; (e) `ERR_PEN_SLEEP_FATAL` latches, stops this runtime's Rust handles and
  the next create goes to Go; a stale fatal latches nothing; two unconfirmed launches latch at launch; (f) Go handles
  under a Rust launch take no ticket.
- `apps/mobile/modules/goat-pen-rs/serviceGroups.test.ts`: unchanged (registration, not versions).

### Verification floor (latest head)

`cargo test --locked -p goat2-client-ffi`; `cargo test --locked -p goat2-mobile-transport`; `cargo clippy -p
goat2-client-ffi -p goat2-mobile-transport --all-targets --locked -- -D warnings`; `cargo fmt --all -- --check`;
`apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --check` (determinism, `check-apple-deps` x3, Swift 6
smoke); vitest `penSleepIngress.test.ts`, `penServicesSwitch.test.ts`, `serviceGroups.test.ts`, `goat-pen/index.test.ts`;
`pnpm --filter @goat/mobile typecheck`; `pnpm lint:oxlint`; `pnpm check:ratchets`; `node scripts/check-discipline.ts
origin/goat2 HEAD`; `git diff --check`; Astra 6.3 plan and code review 0 P0 / 0 P1.

NOT RUN (planned, coordinator): iOS simulator QA, Android Gradle compile/unit tests and a device run.

## Implementation (as built, after both plan rounds)

Where the build differs from the Plan text above, this section wins.

- Owners and calls (`crates/goat2-client-ffi/src/pen_sleep_ffi.rs`): every handle export and `pen_sleep_post_json` take the
  native `owner`; `lookup` checks the owner is open and is the handle's owner under the registry lock (another owner's
  handle is `UnknownHandle`). Post races the owner's cancel; pull and ACK race the handle's cancel (a child of the owner's).
  At most 4 relay calls (pull, ACK, post) wait per owner (`MAX_SLEEP_RELAY_CALLS_PER_OWNER`); a fifth is refused at once,
  so native threads blocked on the relay stay bounded. The runtime-id sweep of the first plan is gone.
- N1 undo by operation token (`crates/goat2-mobile-transport/src/svc/sleep.rs`, `svc/sleep/relay.rs`):
  `enqueue_tracked` returns an enqueue sequence and `withdraw(seq)` removes exactly that entry; `drain_reserved` /
  `settle_drain(token, commit)` reinsert a rollback by sequence; every `accept_relay_batch` has a `delivery` id that
  `release_delivery(id)` matches, so a newer lease of the same digest is never released. Exports: `pen_sleep_enqueue` (returns
  the sequence), `pen_sleep_withdraw`, `pen_sleep_drain` (`{token, json}`), `pen_sleep_settle_drain`, `pen_sleep_pull_json`
  (`{delivery, json}`), `pen_sleep_release_delivery`.
- Native queues: every `GoatPenRs.Sleep` call is a `StaticAsyncFunction` on the group's own queue, never Expo's shared queue
  (the freeze audit rule): local calls on a serial control queue (Swift `DispatchQueue`, Kotlin single-thread
  `CoroutineScope`), pull/ACK/post on an I/O queue (Swift concurrent `DispatchQueue`, Kotlin fixed pool of 4). `stop` is on
  the control queue, so a blocked pull never delays it, and its cancel ends the pull with `ERR_PEN_SLEEP_STOPPED`.
- `apps/mobile/src/freezeGuard.test.ts`: its entry regex missed `StaticFunction`/`StaticAsyncFunction` (no word boundary inside
  the name), so class functions were never reviewed. It now matches them; the four groups' `version()` (sync constant) and
  every Sleep call are recorded with their queue and why they cannot stall it.
- JS (`apps/mobile/src/connection/penSleepIngress.ts`): stale trust changes retire the handle (`stale-trust`, later calls
  reject `ERR_PEN_SLEEP_STALE`); undo runs only for a `stale` settlement. Native modules load through the lazy loaders
  (`loadExpo`, `loadPenNative`), so the module adds nothing to app start.
- The relay client tests live in the FFI crate (`crates/goat2-client-ffi/tests/pen_sleep_ffi.rs`) against a loopback fake
  relay with one thread per connection; the core token tests are `crates/goat2-mobile-transport/tests/svc_l2c_sleep_reserve.rs`.

## Verification

Gates on `b5e14f759d` (all exit 0; rerun after each review fix, last on `40926a9cc8`: Rust suites, clippy, fmt and the bindings
check on `b5a40b728a`, 8 mobile vitest files / 273 tests, typecheck, oxlint, ratchets, discipline and diff check on `40926a9cc8`):

- `cargo test --locked -p goat2-mobile-transport`: 246 passed, 0 failed (14 suites, `svc_l2c_sleep_reserve` 10).
- `cargo test --locked -p goat2-client-ffi`: 121 passed, 0 failed (15 suites, `pen_sleep_ffi` 15, `bindgen` unchanged and green).
- `cargo clippy -p goat2-client-ffi -p goat2-mobile-transport --all-targets --locked -- -D warnings`: ok. `cargo fmt --all -- --check`: ok.
- `apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --check`: Apple FFI dependency check passed on aarch64-apple-ios,
  -ios-sim and -darwin; deterministic; Swift 6 smoke passed (`ios/tests/SleepSmoke.swift` runs before `smoke: ok`).
- vitest (8 files, 265 tests): `penSleepIngress.test.ts` (12), `penServicesSwitch.test.ts`, `serviceGroups.test.ts`,
  `goat-pen/index.test.ts`, `goat-pen/native-queue.test.ts`, `freezeGuard.test.ts`, `startupModuleGraph.test.ts`,
  `hermesRuntimeSafety.test.ts`.
- `pnpm --filter @goat/mobile typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets` (rust-file-lines-over-1000 at 129 / 134),
  `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings), `git diff --check origin/goat2`: ok.

Fail-first evidence by mutation (each applied alone, the named test run red, then restored):

| mutation | red test |
|---|---|
| drain rollback pushes to the front (no sequence merge) | svc_l2c_sleep_reserve overlapping_drains_rolled_back_out_of_order_keep_the_enqueue_order |
| `release_delivery` ignores the delivery id | svc_l2c_sleep_reserve releasing_a_stale_delivery_leaves_a_newer_lease_of_the_same_digest_alone |
| FFI `lookup` ignores the handle's owner | pen_sleep_ffi owners_isolate_handles_and_closing_one_stops_them_all |
| FFI `register` accepts a closed owner | pen_sleep_ffi owners_isolate_handles_and_closing_one_stops_them_all |
| no relay-call cap per owner | pen_sleep_ffi an_owner_has_at_most_four_relay_calls_waiting |
| JS stale drain not rolled back | penSleepIngress rolls back a drain whose result went stale ... |
| JS stale pin / requireAuth(false) not retired | penSleepIngress retires a handle whose pin or requireAuth(false) went stale ... |
| JS processed fatal does not stop Rust handles | penSleepIngress latches on a fatal Rust fault ... |
| freeze guard regex without `Static` | (inverse) the extended guard listed 38 unreviewed Sleep and `version()` entries until they were recorded |

NOT RUN: Swift compile of `GoatPenRs+Sleep.swift` / `GoatPenRsModule.swift` inside the Expo pod and the iOS simulator (needs
an Xcode app build; coordinator Mac QA queue). NOT RUN: Kotlin compile and Android unit tests (`./gradlew :goat-pen-rs:compileDebugKotlin
:goat-pen-rs:testDebugUnitTest`; no kotlinc or Android SDK here; coordinator). NOT RUN: a device run against a live relay.
NOT RUN: CI (no labels, per the lane brief).

## Decisions

- 2026-12-18 lead: relay HTTP runs in Rust inside `goat2-mobile-transport` (reusing the L2-A HTTPS client) to keep Go's
  native-only request signing, redirect refusal and body caps; JS fetch would move the noise key's signatures into JS.
- 2026-12-18 lead: the handle registry lives in Rust, scoped to one owner per native module instance (opened in
  `OnCreate`, closed in `OnDestroy`); the group files keep only the module-to-owner map.
- 2026-12-18 lead: the Rust path keeps the core's nodeId-checked pin; the JS API takes the nodeId on both backends.
- 2026-12-18 lead: Rust handles never fail over to Go mid-life; latch retires and zeroizes them, new handles go to Go.

- 2026-12-18 lead: merged `origin/goat2` `74bac6ae2b` (L2-B-wire #6272, L2-A-wire #6273, #6279, #6280, #6284) into the branch
  with one merge commit. Conflicts kept both sides: `crates/goat2-client-ffi/src/lib.rs` (`pen_http_media_ffi`,
  `pen_pairing_ffi`, `pen_sleep_ffi`), `SmokeMain.swift` and `generate-bindings.sh` (PairingSmoke and SleepSmoke),
  `Cargo.lock` (now identical to goat2's). The auto-merged FFI `Cargo.toml` declared `zeroize` twice (L2-A added it too); the
  duplicate is gone. `GoatPenRsModule` keeps Pairing's `OnDestroy` teardown and Sleep's owner lines.
  `freezeGuard.test.ts`: with static class functions now matched, the Pairing and HttpMedia classes surfaced 58 entries
  no guard had reviewed. They are recorded from their code: HttpMedia's sync calls as constant-time reads, flags and cancels
  on the JS thread; Pairing's and HttpMedia's Promise calls under a new `HANDOFF` reason, accepted on Expo's shared queue
  only for an entry that hands its Promise and work to its own queue or a Rust runtime (the guard checks each such entry's
  closure takes a Promise). A Promise parameter alone does not classify an entry: `goat-native-controls` `openFile` takes one
  and stays a known P2.

## Review log

- 2026-12-18 Astra 6.3 (high/default) plan review round 1 at `9fa9ba4dc2`: FAIL with 3 P1. Fixed above: (1) pull, ACK and
  post run on the group's bounded native I/O pool with a Promise, CPU-only calls and `stop` stay on Expo's queue, and
  `stop` cancels a blocked request; (2) handle ownership is scoped to the native module instance (owner opened in
  `OnCreate`, closed in `OnDestroy`, late creates refused), so a reload to Go zeroizes the old keys; (3) drain reserves the
  envelopes until the settlement and rolls them back when stale; a stale enqueue is withdrawn and a stale pull releases its
  leases. P2 taken: Go's empty 2xx post answers kept; relay errors carry the status only; ACK binding negatives, an
  independent signer (Go conformance vector), concurrent and cancelled ACK and stale fatal are tested.
- 2026-12-18 Astra 6.3 plan review round 2 at `b21316c3b6`: FAIL with 3 P1 (the round-1 P1s were confirmed fixed for
  single operations). Fixed in the implementation, verified by the code review (owner rule: at most two plan rounds):
  (1) every handle call and post carries the native owner, checked with the handle's owner under the registry lock, and
  post races the owner's cancel; (2) a stale pin or `requireAuth(false)` retires the handle (stopped in Rust, later calls
  reject `ERR_PEN_SLEEP_STALE`), so a trust change the caller was told failed never stays in force; a stale
  `requireAuth(true)` only strengthens trust and is kept; (3) undo is per operation: `enqueue_tracked` returns an enqueue
  sequence and `withdraw(seq)` removes exactly that entry, a drain rollback reinserts by sequence (any settlement order
  keeps the enqueue order), and each relay delivery has an id that `release_delivery(id)` matches, so a newer lease of the
  same digest is never released; undo runs only for `stale`, never for `duplicate`. Core tests
  `crates/goat2-mobile-transport/tests/svc_l2c_sleep_reserve.rs`; mutation proof: push-front rollback fails
  `overlapping_drains_rolled_back_out_of_order_keep_the_enqueue_order`, a delivery-blind release fails
  `releasing_a_stale_delivery_leaves_a_newer_lease_of_the_same_digest_alone`.
- 2026-12-18 Astra 6.3 code review round 1 at `996a2650c5`: FAIL with 5 P1 and 4 P2. All fixed, each with a test that fails
  without the fix: (1) generated Kotlin declared `val message` next to `override val message`: the Rust error field is now
  `detail` and `pen_sleep_ffi` asserts the generated Kotlin error class has no `message` field; (2) the Swift exception's
  stored `message` shadowed `Exception.message` (`24a3d2be87`; checked by typechecking the group file against a stub of the
  Expo APIs it uses and the real generated bindings, which rejects the old file); (3) a call dispatched while a stale
  `requireAuth(false)` was unsettled could deliver: enqueues and trust changes now fence later calls on the handle until
  they settle and undo, and a processed result is delivered only while its handle still serves calls; (4) a create settling
  next to another call's fatal registered too late to be stopped: Rust handles register synchronously in the settlement;
  (5) `withdraw` missed an envelope held by a drain reservation: it now removes it there too (core test covers commit and
  rollback). P2: a failed drain commit reports a fault (fatal) or retires the handle (refusal) and still returns the items; a
  stale auto-ACK pull releases its delivery too; a stopped Rust handle keeps a retired record and never falls through to
  Go; a failed owner open makes later calls reject `ERR_PEN_SLEEP_FATAL` instead of `STOPPED`. Mutation proof: no fence ->
  both fence tests red; registration two microtasks later -> the concurrent fatal test red.
- 2026-12-18 Astra 6.3 code review round 2 at `ef6ab590bd`: FAIL with 2 P1 and 2 P2 (the five round-1 P1s confirmed closed).
  Fixed, each with a test that fails on `ef6ab590bd` (4 of 20) and passes after: (1) a failed drain commit took a new ticket,
  which in the background or after a reload stopped unrelated handles or latched a newer activation: it now retires only
  that handle (`uncertain`), takes no ticket and latches nothing; only a Rust fault in a call's own settlement latches;
  (2) pull, ACK and post read the caller's mutable options across awaits: they snapshot them first and use the captured
  handle id for dispatch, result and undo. P2: an undo that fails (a refused withdraw) retires the handle before a waiting
  call can run on it; a stop whose native call failed is retried by the next stop. The task asks for a code review with
  0 P0 / 0 P1, so a focused round 3 verifies these fixes (one round beyond the repo's two-round default, by the lane brief).
- 2026-12-18 Astra 6.3 code review round 3 (focused) at `40926a9cc8`: PASS, 0 P0 / 0 P1. The four round-2 repros fail before and
  pass after; extra probes (late commit across background, reload and a new activation; options changed before dispatch and
  during I/O; failed withdraw; stop retry; 200 queued enqueues) pass. P3, fix forward: stopped Rust handle records stay in
  the per-runtime table (1,000 create/stop cycles keep 1,000 small records, no live handle); a disjoint Rust id namespace
  would let a successful stop drop its record without routing the id to Go.

## Open gaps

- P3 above (record retention per JS runtime).
- NOT RUN (coordinator): Expo pod Swift compile and iOS simulator QA with the Release Hermes build; Android Gradle compile
  and unit tests; a device run against a live relay; CI labels.
- No app screen calls the sleep ingress yet; future callers import `apps/mobile/src/connection/penSleepIngress.ts` (not
  GoatPen's functions) so the services switch routes them.

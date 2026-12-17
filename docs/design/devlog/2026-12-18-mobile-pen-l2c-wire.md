# Mobile Pen Phase 2 L2-C-wire: sleep ingress v2 on Rust through UniFFI, GoatPenRs.Sleep and the services switch

## Goal

Connect the L2-CD-core sleep ingress (\`crates/goat2-mobile-transport/src/svc/sleep.rs\`, \`svc/sleep/relay.rs\`) to the
phone end to end: UniFFI (\`crates/goat2-client-ffi\`), the \`GoatPenRs.Sleep\` Expo class (Swift and Kotlin, \`version() = 1\`)
and a JS entry point that routes every sleep call through the \`sleep\` group of \`apps/mobile/src/lib/penServicesSwitch.ts\`.
The default stays Go (L2-S fallback). With the group configured \`rust\` on a binary whose \`Sleep.version()\` is at least 1,
a sleep handle is created, pinned, pulled, acknowledged, exported and stopped in Rust with no GoatPen call.

Classification: C4 (secret key material and Ed25519 trust pins crossing a new FFI surface, a public native contract,
relay authentication, mobile rollback invariants).

## Baseline and audit evidence

Baseline \`origin/goat2\` at \`6c942b38b8\` (2026-12-18, after #6243 L2-CD-core and #6253 L2-S).

- The app has no caller of the sleep ingress today: \`rg SleepIngress apps/mobile/src\` is empty. The only entry points are the
  GoatPen JS functions \`apps/mobile/modules/goat-pen/index.ts:1388-1554\` (create, restore, restore state, ACK version,
  export, lease duration, release lease, trusted sender, require auth, enqueue, open, drain, pull, ACK, post, seal, seal
  signed, stop) and their tests. Their native side is \`apps/mobile/modules/goat-pen/go/sleep_ingress.go\` (penbridge over
  \`pen/mobile\`), which keeps handles in a per-module map.
- Go pins by key only (\`penbridge.SleepIngress.AddTrustedSender(ed25519Pub)\`). The Rust core pins only by
  \`(nodeId, key)\` with \`nodeId == node_id(key)\` (\`svc/sleep.rs:678\`, L2-CD-core decision "a key-only trust call is not offered").
- Go does the relay HTTP itself (\`pen/mobile/sleep_ingress.go:745-1010\`, \`sleep_ingress_ack.go:148-216\`): GET
  \`/v1/sleep-ingress/{deviceId}?limit=&cursor=\`, POST \`/v1/sleep-ingress/{deviceId}\` and \`.../ack\`, each signed with the
  phone identity's Ed25519 key over the canonical messages (headers \`X-Pen-Account-Id\`, \`X-Pen-Timestamp\`,
  \`X-Pen-Signature\`, \`X-Pen-Sign-Pub\`; the body repeats \`signPub\`, \`ts\`, \`proof\`), redirects refused, pull body
  <= 4 MiB, post/ack body <= 64 KiB, error body truncated to 512 bytes, default timeout 15 s, cancelled by \`Stop\`.
  The base URL rule is \`validSleepIngressBaseURL\` = no userinfo, query or fragment, then \`validPushBaseURL\`.
- The Rust core has no I/O. \`goat2-mobile-transport\` already has an HTTPS client (\`svc/login/https.rs\`, L2-A-core:
  native-tls on Apple, rustls/webpki elsewhere, one connection per request, response cap, timeout, plain http only to
  loopback), used by \`svc/push.rs\` for the same relay with the same signed-header pattern. It is \`pub(crate)\`, so the
  relay client must live in that crate. \`PenIdentity::from_phone_noise_key\` derives the same signing key as Go
  \`pen/mobile/mobile.go:67-79\`. \`push::push_base_url\` is Go \`validPushBaseURL\`; \`pen::login::valid_account_id\` and
  \`push::valid_push_device_id\` are Go's validators.
- \`crates/goat2-client-ffi/tests/bindgen.rs:145\` requires every export to be synchronous (no \`async\` in Swift, no
  \`suspend fun\` in Kotlin). A blocking call therefore drives its future on a runtime inside the FFI call, and native
  calls it off the JS thread. Expo modules core 58.0.22 has \`StaticAsyncFunction\` on classes on both platforms
  (\`ios/Api/Factories/StaticFunctionFactories.swift:36\`, \`ClassComponentBuilder.kt:334\`).
- L2-S contract (\`docs/design/devlog/2026-12-17-mobile-pen-services-switch.md\`): a ticket is taken right before each
  dispatch and settled once; Rust only starts in the foreground; background and reload retire the activation so late
  results are \`stale\`; \`fatal\` latches the group; \`version() < 1\` keeps the group on Go (\`native-missing\`).

## Plan

### 1. Relay client in Rust (\`crates/goat2-mobile-transport/src/svc/sleep/client.rs\`, new; one \`mod client;\` + re-export in \`svc/sleep.rs\`)

- \`sleep_base_url(raw)\`: Go \`validSleepIngressBaseURL\` (userinfo, query, fragment refused, then \`push_base_url\`). The
  normalized base string is the lease binding's \`base\`, so pull and ACK compare the same form.
- \`pull_from_relay(queue, identity, base, account, device, cursor, limit, auto_ack, timeout, cancel)\`: validates account,
  device and cursor like Go; refuses before any network call when the queue is stopped or no sender is pinned
  (\`AuthNotConfigured\`, a new read-only \`SleepIngressQueue::check_relay_ready\` in \`relay.rs\`); \`limit\` =
  \`effective_pull_limit\`; signs \`pull_message\`; GET with Go's headers; 3xx refused; non-2xx is an error with the
  status and the body truncated to 512 bytes; body capped at 4 MiB by the HTTPS client; \`parse_pull_response(body, limit)\`
  then \`accept_relay_batch(binding, envelopes, now)\`. With \`auto_ack\` and items delivered, it acknowledges them in the
  same call; an ACK failure keeps the items and reports \`ackError\` (Go \`PullFromRelay\`).
- \`ack_relay(queue, identity, base, account, device, digest_csv, timeout, cancel)\`: \`begin_ack\` (whole batch checked
  first, \`None\` = nothing to do); POST \`.../ack\` with relay ids, signed \`ack_message\`; 200/204 -> \`ticket.finish(true)\`,
  anything else -> \`finish(false)\` and an error. A cancelled or failed request drops the ticket, which rolls back
  (RAII, L2-CD-core).
- \`post_sealed(identity, base, account, device, envelope, timeout)\`: Go \`PostSealedSleepEnvelope\` (envelope length
  bounds, signed \`post_message\` over the envelope digest, response <= 64 KiB, strict JSON \`{id, queuedAtMs}\`, id checked).
- Timestamps come from the wall clock at signing (Go \`time.Now().UnixMilli()\`); lease times from the same clock.
- \`cancel: &Cancel\` (\`svc::common\`): every request races \`cancel.canceled()\`; a cancelled call returns \`Stopped\`.

### 2. FFI (\`crates/goat2-client-ffi/src/pen_sleep_ffi.rs\`, new; one \`mod\` + \`pub use\` line in \`lib.rs\`)

- A process-wide handle registry in Rust: \`handleId -> (runtimeId, SleepIngressQueue, Cancel)\`, ids 16 random bytes
  base64url, at most 64 live handles. Every create or restore passes the JS runtime's \`runtimeId\` (random per JS
  runtime, made by the JS facade); a create from a new runtime stops every handle of older runtimes (a JS reload leaves
  their ids unreachable, and their private keys must not stay in memory). Swift and Kotlin then hold no state.
- Synchronous exports, strings in and out (JS already speaks base64url and the Go JSON shapes, so one Rust
  serializer serves both platforms and is tested by cargo):
  \`pen_sleep_ffi_version() -> u32\` (1); \`pen_sleep_create(runtime_id, max_depth, max_payload) -> PenSleepCreated
  {handle_id, public_key, private_key}\`; \`pen_sleep_restore(runtime_id, state_b64, max_depth, max_payload) ->
  PenSleepRestored {handle_id, public_key}\` (32-byte scalar or v2 state, like Go); \`pen_sleep_export_state(h)\`;
  \`pen_sleep_set_lease_duration(h, ms)\`; \`pen_sleep_release_lease(h, digest)\`; \`pen_sleep_pin_sender(h, node_id,
  sign_pub_b64)\`; \`pen_sleep_set_require_auth(h, bool)\`; \`pen_sleep_enqueue(h, envelope_b64)\`; \`pen_sleep_open(h,
  envelope_b64) -> payload_b64\`; \`pen_sleep_drain_json(h)\` (Go \`{items, rejectedCount, lastError}\`);
  \`pen_sleep_pull_json(h, noise_key_b64, base_url, account_id, device_id, cursor, limit, auto_ack, timeout_ms)\` (Go
  \`{items:[{id,payload,senderPub,envelopeDigest}], rejectedIds, rejectedCount, lastError, nextCursor, hasMore, ackedCount,
  ackError}\`); \`pen_sleep_ack(h, noise_key_b64, base_url, account_id, device_id, digest_csv, timeout_ms)\`;
  \`pen_sleep_post_json(noise_key_b64, base_url, account_id, device_id, envelope_b64, timeout_ms)\` (Go
  \`{envelopeId, statusCode, queuedAtMs}\`); \`pen_sleep_seal(recipient_pub_b64, plaintext_b64)\`;
  \`pen_sleep_seal_signed(recipient_pub_b64, noise_key_b64, plaintext_b64)\`; \`pen_sleep_stop(h) -> bool\`.
- Blocking calls (pull, ack, post) build a current-thread Tokio runtime per call and \`block_on\` the client future; the
  handle's \`Cancel\` aborts it on \`stop\`. No runtime outlives the call, and none is dropped inside a Tokio worker.
- \`PenSleepError\` (UniFFI error enum): \`Refused { message }\` (validation, crypto, trust, lease, HTTP status, transport),
  \`Stopped\`, \`UnknownHandle\`, \`Fatal { message }\` (entropy failure, a poisoned registry lock, an internal invariant).
  Messages carry the core's error text, never key material or payloads.
- Noise keys and private scalars are decoded into \`Zeroizing\` buffers and dropped after use; payloads cross as
  base64url \`String\` (the same exposure as Go's JSON today).

### 3. Native (\`GoatPenRs+Sleep.swift\`, \`GoatPenRsSleep.kt\` only)

- \`rustVersion = 1\` (\`pen_sleep_ffi_version()\` is asserted equal in the Swift smoke).
- \`StaticFunction("version")\` stays synchronous; every other function is a \`StaticAsyncFunction\` (off the JS thread)
  that forwards to the FFI. \`PenSleepError.Fatal\`, a UniFFI panic or internal error, and any unexpected throwable
  reject with code \`ERR_PEN_SLEEP_FATAL\`; \`Refused\` -> \`ERR_PEN_SLEEP_REFUSED\`, \`Stopped\` -> \`ERR_PEN_SLEEP_STOPPED\`,
  \`UnknownHandle\` -> \`ERR_PEN_SLEEP_UNKNOWN_HANDLE\` (a Swift \`Exception\` subclass with its \`code\`, Kotlin
  \`CodedException\`). No events, no module state, no change to \`GoatPenRsModule\`.

### 4. JS routing (\`apps/mobile/src/connection/penSleepIngress.ts\`, new, + test)

The app-facing sleep API: the GoatPen sleep functions with the same names, arguments and results, except that pinning
needs the sender's nodeId: \`addSleepIngressTrustedSender(handleId, ed25519Pub, nodeId)\` (Go ignores the nodeId, so Go
behavior is unchanged; Rust checks it against the key). `goat-pen/index.ts` is not edited; app code imports sleep from this module. Rules:

- Handle affinity: a handle belongs to the backend that created it, recorded in a per-runtime map. Create and restore
  take a ticket: \`rust\` -> \`GoatPenRs.Sleep\`, fallback -> GoatPen. Calls on a Go handle (or an id this runtime did not
  create) go to GoatPen with no ticket, so they never activate the Rust group.
- Calls on a Rust handle take a ticket each. \`rust\` -> dispatch, then settle: \`ok\`; \`error\` for \`ERR_PEN_SLEEP_REFUSED\`,
  \`ERR_PEN_SLEEP_STOPPED\`, \`ERR_PEN_SLEEP_UNKNOWN_HANDLE\`; \`fatal\` for \`ERR_PEN_SLEEP_FATAL\` and any other rejection.
  A \`stale\` or \`duplicate\` settlement drops the result and rejects with \`ERR_PEN_SLEEP_STALE\`. A fallback ticket
  (background, reloading, latched, storage, exhausted) is settled at once and the call rejects with
  \`ERR_PEN_SLEEP_RUST_UNAVAILABLE\` (its reason attached) without touching either backend: a Rust handle's key and
  leases never move to Go. Background and reload refusals leave the handle usable on the next foreground activation.
- Latch failback: when the group latches (a \`fatal\` settle here, or a fallback ticket with reason \`latched\`), every
  Rust handle of this runtime is retired in JS and stopped in Rust (zeroization only); later calls on them reject with
  \`ERR_PEN_SLEEP_RUST_UNAVAILABLE\` (\`latched\`), and new handles are created on Go. The exported state v2 is byte
  compatible with Go (L2-CD-core interop vectors), so a caller that persisted it restores on Go.
- Teardown is not an operation: \`stopSleepIngress\` on a Rust handle always calls \`Sleep.stop\` (also in the
  background), takes no ticket and has no result to retire. A create or restore whose settlement is \`stale\` stops the
  new Rust handle the same way before rejecting, so no unreachable key stays alive.
- Stateless calls (\`sealSleepEnvelope\`, \`sealSleepEnvelopeSigned\`, \`postSealedSleepEnvelope\`) take a ticket and run on
  the ticket's backend. \`sleepIngressAckVersion\` answers 2 without a native call when this launch chose Rust for the
  group (both backends speak ACK v2 on such a binary) and otherwise asks GoatPen. The legacy unbound
  \`ackSleepIngressRelay\` without \`handleId\` keeps calling GoatPen (it always refuses there, Go
  \`AckRelaySleepEnvelopes\`).
- \`runtimeId\` is 16 random bytes made once per JS runtime (\`globalThis\` slot, like the switch).

### 5. Tests (failure first)

- \`crates/goat2-client-ffi/tests/pen_sleep_ffi.rs\` (new): handle lifecycle through the exports (create/restore/export
  round trip, Go JSON shapes, Go state restored from the L2-CD Go vectors), pin refused on a nodeId that is not the
  key's hash and with no pin a relay pull refused before any request, require-auth, open/drain of v1/v2 envelopes,
  runtime sweep (an older runtime's handles stop, ids then \`UnknownHandle\`), registry cap, stop zeroizes and cancels a
  pull blocked on a silent relay; relay pull/ACK/post against a loopback fake relay (std \`TcpListener\`, HTTP/1.1) that
  verifies path, query, headers and Ed25519 signatures with Go's canonical messages: delivered items leased, ACK sends
  relay ids and consumes digests, a 500 ACK rolls back so the item is redelivered, auto-ACK, 3xx refused, oversize body
  refused; generated Swift and Kotlin contain the sleep exports and stay synchronous.
- \`apps/mobile/modules/goat-pen-rs/ios/tests/SleepSmoke.swift\` (new, called from \`SmokeMain.swift\`, listed in
  \`generate-bindings.sh\`): Swift 6 against the real library: version, create, seal signed to the handle, pin, open,
  export/restore, stop, coded errors.
- \`apps/mobile/src/connection/penSleepIngress.test.ts\` (new): with the real switch over an in-memory KV and fake
  GoatPen and GoatPenRs modules: (a) default: every call reaches GoatPen, GoatPenRs is never called, no activation is
  written; (b) \`rust\` + \`version() = 1\` + foreground: create, pin (nodeId forwarded), require auth, pull, ACK, export,
  release, drain, seal, post and stop all reach \`GoatPenRs.Sleep\` and GoatPen records zero calls, counters
  \`actual\`/\`success\` match; (c) \`version() = 0\` (OTA JS on an old binary) and a missing class: Go, reason
  \`native-missing\`; (d) N1: background between dispatch and result -> \`stale\`, result dropped, a stale create stops
  its handle; a Rust-handle call while backgrounded is refused with no backend call; (e) \`ERR_PEN_SLEEP_FATAL\` latches,
  stops this runtime's Rust handles and the next create goes to Go; two unconfirmed launches latch at launch; (f)
  Go handles under a Rust launch take no ticket.
- \`apps/mobile/modules/goat-pen-rs/serviceGroups.test.ts\`: unchanged (it checks registration, not versions).

### Verification floor (latest head)

\`cargo test --locked -p goat2-client-ffi\`; \`cargo test --locked -p goat2-mobile-transport\`; \`cargo clippy -p
goat2-client-ffi -p goat2-mobile-transport --all-targets --locked -- -D warnings\`; \`cargo fmt --all -- --check\`;
\`apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --check\` (determinism, \`check-apple-deps\` x3, Swift 6
smoke); vitest \`penSleepIngress.test.ts\`, \`penServicesSwitch.test.ts\`, \`serviceGroups.test.ts\`, \`goat-pen/index.test.ts\`;
\`pnpm --filter @goat/mobile typecheck\`; \`pnpm lint:oxlint\`; \`pnpm check:ratchets\`; \`node scripts/check-discipline.ts
origin/goat2 HEAD\`; \`git diff --check\`; Astra 6.3 plan and code review 0 P0 / 0 P1.

NOT RUN (planned, coordinator): iOS simulator QA, Android Gradle compile/unit tests and a device run.

## Decisions

- 2026-12-18 lead: relay HTTP runs in Rust inside \`goat2-mobile-transport\` (reusing the L2-A HTTPS client) to keep Go's
  native-only request signing, redirect refusal and body caps; JS fetch would move the noise key's signatures into JS.
- 2026-12-18 lead: the handle registry lives in Rust and is swept per JS runtime, so the group files hold no state and
  \`GoatPenRsModule\` stays untouched (parallel lanes).
- 2026-12-18 lead: the Rust path keeps the core's nodeId-checked pin; the JS API takes the nodeId on both backends.
- 2026-12-18 lead: Rust handles never fail over to Go mid-life; latch retires and zeroizes them, new handles go to Go.

## Review log


# P12-9: native frame ingress into the Rust client core, per-socket heartbeat, 2 ms iOS batch window, CardIndexes FFI

Lane: PRD Part 12, Wave E, P12-9 (PABCD loop). Base: `origin/goat2` @ `2a29c661ecd` (P12-8 #5476, P12-9a #5495, P12-12
#5493, P12-13 #5491 merged). Class: C3 (new FFI surface, a native transport hook on the phone's socket reader, shared
wire code in `packages/client-runtime`). The safe default `mobile.clientCore = "rn"` keeps today's path: nothing
registers a frame sink, so every frame reaches JS exactly as before.

## Problem

1. iOS `InboundBatcher` holds bursts for 16 ms while its comments, the Android twin and the module say 2 ms. #5194
   (thermal pass, no device measurement) moved iOS alone to 16 ms; the window adds up to 16 ms of latency to every
   burst frame after the first. Rust-consumed deltas (below) no longer cross to JS, which was the cost the wider window
   tried to cut.
2. P12-8 built `ClientCoreEngine` but nothing feeds it from the socket. The phone's reader threads (Swift/Kotlin, one
   per Go Pen socket) hand every frame to JS. To keep `text_append` deltas out of Hermes, the reader must ask Rust per
   frame: consume it, pass it on, or both, with one JSON decode in Rust and none in Swift/Kotlin.
3. Frames Rust consumes never reach the JS wire, so `wire.ts` (90 s silence watchdog) and `penSocket.ts` (governor
   lease: a direct socket closes after 60 s relay / 300 s LAN idle) would see a streaming socket as silent. The
   heartbeat P12-8 added is per engine; it must be per socket, and one socket's traffic must never keep another
   socket alive (a dead Host B must still trip its own 90 s watchdog while Host A streams).
4. `CardIndexes` (P12-7) is not reachable from Swift/Kotlin.

## Plan

### Rust: `crates/goat2-client-ffi`
- `src/raw_ingress.rs`: `ClientCoreEngine::classify_and_ingest_raw(raw_utf8) -> Result<RawIngestDecision>`.
  - Routing table in the engine's core state: `route_subscription(sub_id, scope)` (opens the scope when not held and
    remembers it opened it), `unroute_subscription(sub_id)` (the last route of a scope it opened removes the scope),
    `remove_scope` / `retain_account_generation` drop routes to removed scopes. Routes are bounded.
  - No route held: `Passthrough` without decoding. Otherwise one serde pass reads `type`, `subId` and keeps the
    other fields as raw spans; only a routed frame of an ingestible type decodes those spans.
  - Never intercepted (checked before any route lookup): `phone_hello`, `host_status`, `ping`, `command_result`,
    `error`, `phone_alert`, `computer_use_state`, `appearance_updated`, `live_view_control_changed`,
    `notification_dismissed`, the grant `transport_negotiated` and every other `transport_*` type (the brief's
    `transport_grant` included). Only five types can be taken at all; every other type passes.
  - `text_append` on a routed subscription whose scope takes the thread and machine: `Consumed`; when the reducer
    asks for a resync, the decision carries `resync_needed` with the exact `resync_item` frame to send.
  - `thread_event` / `thread_event_batch` (every line: `run.started`, `item.completed` with `outputPersisted` as
    threadSync reads it, `run.finished`, others as `Other { seq }`), `thread_reset` (an `epoch_changed` reset or any
    other reason drops the thread once) and `thread_caught_up` (cursor): `ConsumedAndPassthrough`.
  - Rust ignored it (scope not held, thread or machine outside the scope) or it is malformed: `Passthrough`, so no frame
    is lost. A malformed routed frame is counted (`EngineStats::raw_rejected`).
  - Only `Consumed` frames count as transport activity (JS sees the others and touches its own watchdog).
- `src/indexes.rs`: `CardIndexes` object (core `CardIndexes` behind a lock, `Poisoned` after a panic) with every
  core method, and the records (`ChildCard`, `LaunchedBy`, `HeldCard`, `IndexNotifications`, `FollowedThread`,
  `FollowedThreadKey`, `IndexSizes`, `NodeCardCount`) as `uniffi::remote`, so a field change in the core breaks this
  build. Same megazord library; sync exports only.
- Dependencies: `serde` (derive) and `serde_json` (`raw_value`), both workspace deps already.

### Native: goat-pen (Go Pen bridge)
- `ios/InboundBatcher.swift` default window 2 ms (Swift test RED first).
- `ios/NativeFrameIngress.swift`, `android/.../NativeFrameIngress.kt` (no Expo import, testable alone):
  `NativeFrameSink` (`ingest(socketId, text) -> NativeFrameDecision { deliverToJS, reply }`, `socketClosed`), and a
  process-wide registry. `GoatPenModule.registerSocketIngress(socketId, sink)` / `unregisterSocketIngress(socketId)`.
- `GoatPenModule.{swift,kt}` reader loop: ask the registry per frame (no sink: deliver as today); send `reply` on the
  socket's send queue; enqueue to the batcher only when `deliverToJS`; on close, tell the sink after the batch flush.

### Native: goat-pen-rs
- `ios/GoatClientCoreSockets.swift`, `android/.../GoatClientCoreSockets.kt`: one `ClientCoreEngine` + bridge per
  socketId (`attach`, `detach`, `route`, `unroute`), implementing `NativeFrameSink`. A thrown decision passes the
  frame to JS and detaches that socket's engine (later frames go straight to JS). Close: unregister, flush the
  heartbeat tail and pending changes on the bridge queue, unsubscribe, release the engine.
- `GoatPenRsModule.{swift,kt}`: thin Expo glue; every `onTransportActivity` carries `socketId`.
- Not autolinked: no `expo-module.config.json` / podspec / gradle project change. This Mac has no Xcode, no iOS or
  Android Rust targets and no JDK, so an app build with the Rust library cannot be proven here; the README lists what the
  linking slice adds. `freezeGuard.test.ts` gets every goat-pen-rs entry (it already failed on the base for P12-8's
  `stats`).

### JS
- `modules/goat-pen/index.ts`: `onTransportActivity(socketId, listener)` over the optional `GoatPenRs` native module
  (resolved on first use; absent module: a no-op subscription), fanned out by socketId; events without a string
  socketId are dropped.
- `src/connection/penSocket.ts`: after open, subscribe for its socketId; while OPEN, an event touches the governor
  lease and dispatches `"activity"`; removed in `finish()`.
- `packages/client-runtime/src/goat2/wire.ts`: an `"activity"` event touches the silence watchdog unless closed; the
  listener is removed in `finish()` and `dispose`.

## Verification plan

- RED -> GREEN: Swift `InboundBatcher` default (`tests/swift/run.sh`); wire + penSocket: 120 s of activity-only
  traffic keeps the wire and a direct lease alive, and a silent second socket's wire still closes at 90 s while the
  first streams; ffi `tests/raw_ingress.rs` and `tests/card_indexes.rs`.
- `generate-bindings.sh --check` with the Swift 6 smoke test extended to `NativeFrameIngress` +
  `GoatClientCoreSockets` (per-socket isolation, socketId on every heartbeat, passthrough of handshake frames).
- Gates on the final head: `cargo fmt --all --check`, `cargo test --locked -p goat2-client-ffi -p goat2-client-core`,
  `cargo clippy -p goat2-client-ffi --all-targets -- -D warnings`, `python3 scripts/check-layers.py`, mobile and
  client-runtime typecheck, the touched `vp test` suites (freezeGuard, reactCompilerCoverage, colorClassCoverage),
  `pnpm check:ratchets`, check-discipline.

## Status

A gate done (below); build done; C gate and final gates recorded below.

## Audit (A gate)

Grok 4.7 (codex, xhigh), plan review at `9b15aec9cd9`: GO-with-fixes, two P1s. `aside exec` was not usable on this
machine (its default model is not available for the account), so the A gate had one reviewer; the C gate adds an Opus
5.5 review.

- P1-1 (taken): consuming every routed `text_append` leaves the JavaScript projection (`state.streaming`,
  `state.toolOutput`, the 100 ms text flush in `threadMethod.ts`) without live text and without tool output an
  `item.completed` line omits. Fix: the engine takes nothing while no change drainer is subscribed, so a route only
  works for a surface that draws from the core (RED -> GREEN: `nothing_is_taken_without_the_change_drainer`, fails with
  the check removed). The routing slice owns the rest of the contract (README "Socket ingress").
- P1-2 (taken): a route added mid-stream split an item between JavaScript (its prefix) and Rust (a native resync and the
  host's replace). Fix: per-item ownership. Rust takes an item only when it saw the item start (offset 0 or a replace);
  an item whose first frame after the route lands mid-stream stays JavaScript's (passed on, never applied in Rust, never
  resynced natively), a replace for it included, until `item.completed`, `run.finished`, a reset or its scope going
  (RED -> GREEN: `an_item_that_started_before_the_route_stays_with_javascript`). Core: `ClientCore::holds_live_item`.
- Epoch rule (P2, already so): `thread_reset` records `{epoch, seq 0}` first, so the replay's `thread_caught_up` keeps
  the epoch; a same-epoch reset drops the thread once (`a_thread_reset_drops_the_thread_once`).
- Failed native reply (P2, taken): when the `resync_item` send fails, goat-pen releases the socket's sink, so JavaScript
  takes the socket's later frames instead of a stuck gap.
- `blob: null` is no blob (P3, already so; pinned in `structural_lines_apply_in_rust_and_still_reach_javascript`).
- 2 ms window (P2, noted): the default `rn` path still sends every frame to JavaScript, so 2 ms restores the window
  Android and the module comments kept since Phase 0 rather than relying on Rust ingress; #5194 changed iOS alone
  without a device measurement. The device energy run in that entry's open gaps covers both windows.
- `page` lines never enter the core (P2, noted): a completion that exists only in history does not clear a Rust stream;
  live completions arrive as `thread_event`.
- The process-wide engine P12-8's `GoatPenRsModule` built (heartbeat without a socket id) is gone; JavaScript drops any
  heartbeat without a string socket id.

## Found on the base

- `apps/mobile/src/freezeGuard.test.ts` failed on `2a29c661ecd`: P12-8's `GoatPenRs` `stats` entries were not reviewed.
  Every goat-pen-rs entry is registered now.
- `cargo test -p goat2-client-core` failed on `2a29c661ecd`: #5493 added message footer `actions` to the shared feed
  fixture after #5495's Rust port of the feed reducer (`tests/support/feed_reducer.rs`); the port now checks them.
- `apps/mobile/src/features/threads/thread-settings-sheet-state.test.ts` (react project) fails to load with
  `SyntaxError: Unexpected token 'typeof'`, also with the base version of every file this branch touches; not changed here.

## Verification (build head `5bb6154ad45`, juniui-Macmini, macOS, Rust 1.95, Swift 6.2, Node 26.12.1)

RED -> GREEN (each new test seen failing without its change):

| Change | Test | Without the change |
|---|---|---|
| iOS batch window 2 ms | `modules/goat-pen/tests/swift/run.sh` `testDefaults` and the window tests | 3 failures (16 ms default) |
| Wire counts `activity` | `packages/client-runtime/src/goat2/wire.activity.test.ts` (3 tests) | 3 failed (closed at 90 s while streaming) |
| PenSocket heartbeat -> lease and wire | `apps/mobile/src/connection/penSocket.activity.test.ts` (real goat-pen wrapper, wire, governor; 120 s of heartbeats, a dead second host closes at 90 s) | failed: the streaming direct socket was evicted at 60 s |
| No drainer, nothing taken (A gate P1-1) | ffi `nothing_is_taken_without_the_change_drainer` | failed |
| Per-item ownership (A gate P1-2) | ffi `an_item_that_started_before_the_route_stays_with_javascript` | failed |

Gates on the head:

- `cargo fmt --all --check`: clean. `cargo test --locked -p goat2-client-ffi -p goat2-client-core`: 117 passed, 0 failed (22
  binaries; ffi: 17 raw ingress, 4 card indexes, 10 contract, 5 snapshot, 1 bindgen). `cargo clippy --locked -p goat2-client-ffi
  -p goat2-client-core --all-targets -- -D warnings` and the ffi with `--features bindgen-cli`: clean.
  `python3 scripts/check-layers.py --manifests`: ok, 60 crates, 0 violations.
- `apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --check`: deterministic, 80 engine methods exported, the Swift 6
  smoke test passes (now also three sockets: A streams with a drainer and only A beats, B passes handshake, grant and A's
  subscription id, C without a drainer passes everything, A's gap returns the `resync_item` frame, A's close releases it).
  `modules/goat-pen/tests/swift/run.sh`: ok (batcher, NativeFrameIngress, LAN discovery).
- `pnpm --filter @goat/mobile typecheck`, `pnpm --filter @goat2/client-runtime typecheck`: exit 0.
- Mobile `vp test run --project unit --project react`: 1043 of 1044 files, 9591 tests passed, 1 skipped (the one file is
  the base failure above). Includes freezeGuard, reactCompilerCoverage, colorClassCoverage, hermesRuntimeSafety,
  startupModuleGraph, the goat-pen module tests and every PenSocket test. Client-runtime `vp test run`: 440 files, 4911
  tests passed.
- `pnpm check:ratchets`: exit 0. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

NOT RUN: Kotlin compile and the Android unit test `NativeFrameIngressTest.kt` (no JDK or kotlinc on this Mac).
NOT RUN: iOS and Android app builds with goat-pen-rs linked, and iOS/Android Rust target builds (no Xcode, no iOS or Android
Rust targets; toolchain installs are owner-only), so goat-pen-rs stays unlinked. NOT RUN: the Expo glue compile of
`GoatPenModule.swift` / `GoatPenRsModule.swift` (needs ExpoModulesCore and the Go framework). NOT RUN here: the iOS
Simulator screenshot for the PR Evidence check (no Simulator on this Mac; captured on the owner's Mac for the PR head).

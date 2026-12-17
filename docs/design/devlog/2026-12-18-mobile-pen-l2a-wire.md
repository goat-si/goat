# Mobile Pen Phase 2 L2-A-wire: pairing, login, account room and push from JS through GoatPenRs.Pairing to Rust

## Goal

Wire the L2-A-core services (#6251, `crates/goat2-mobile-transport/src/svc/{pairing,login,room,push}.rs`) end to end:
UniFFI (`crates/goat2-client-ffi/src/pen_pairing_ffi.rs`) -> `GoatPenRs.Pairing` (Swift and Kotlin, `version() = 1`) -> the
mobile JS call sites, routed per operation by the `pairing` group of `apps/mobile/src/lib/penServicesSwitch.ts` (L2-S, #6253).
The default stays Go (every group starts on its fallback), so users see no change until the group is configured `rust`.
With the group on Rust, pairing, device and Apple login, account admission, the room key, the account room and push run
without a single GoatPen (Go) call, which the JS tests prove.

Class C4: authentication and account admission, secrets crossing the FFI (noise keys, invite secret, room key,
entitlement, push token, device code, assertion), a new UniFFI surface (public contract), persisted switch rollback rules.

## Baseline and audit evidence

Baseline `origin/goat2` at `6c942b38b847` (#6253 L2-S on top of #6251 L2-A-core). Read at that commit:

- Rust core API (`svc/pairing.rs`): `ServicePair::open(opts, identity, winners, cached, cancel, flag, service, invite)`,
  `request(method, path, body, timeout)` (GET/POST, 8 MiB cap, a deadline or oversize closes the stream), `close()`,
  `code()`, `sas_b64()`, `handshake_hash()`; `ListedProbe { opts, identity, winners, cached, service, ws_path }` implements
  `PairProbe::probe() -> Issued | NotIssued` (dial listed + inner WebSocket upgrade + close 1000, 30 s bound).
  `svc/login.rs`: `start_device_login`, `poll_device_token`, `sign_in_with_apple` (bridge JSON via `to_bridge_json`, same
  shape as Go `encodeMobileDeviceTokenResult`), `account_phone_admit` (re-exported from `pen::account`).
  `svc/room.rs`: `fetch_account_room_key` (+ `RoomKeyFetch::to_bridge_json`), `AccountRoomSub::subscribe(handle, identity,
  account, key, relay, entitlement, listener, policy, timings)`, `update_network_state`, `stop` (no listener call after it
  returns except the final "stopped"). `svc/push.rs`: `register_push_device`, `unregister_push_device`.
  Credential policy: `RelayCredentialPolicy::production(channel)` (https + the channel's compiled allowlist).
- Go bridge being replaced (`apps/mobile/modules/goat-pen/ios/GoatPenModule.swift`, `index.ts`): `pair` -> `{pairingId, code,
  sas, handshakeHash}`, `pairRequest` -> `{status, body}` (rejects `ERR_PEN_PAIR_REQUEST`), `closePairing`,
  `startMobileDeviceLogin`/`pollMobileDeviceToken` -> bridge JSON (rejects `ERR_PEN_ACCOUNT_LOGIN`),
  `requestAccountPhoneAdmit`/`fetchAccountRoomKey` -> JSON (rejects through `openFailure`: `ERR_PEN_REFUSED` /
  `ERR_PEN_OVER_CAP` / `ERR_PEN_OPEN`, with the `ERR_PEN_REFUSED: ERR_PEN_UNLISTED:` / `ERR_PEN_UNREGISTERED:` markers of
  `go/refused.go`), `GoatPenAppleSignIn.exchange` (opaque `ERR_PEN_APPLE_SIGN_IN`), account room
  subscribe/update/stop + `onAccountRoom{Presence,State,Error}` events, `registerPushDevice` -> `{deviceId, statusCode,
  registered, registeredAtMs}`, `unregisterPushDevice`, `newIdentity`, `signPubFromKey`, `noisePubFromKey`.
- JS call sites (the whole list, `rg` over `apps/mobile/src`):
  `connection/penPairingPlatform.ts` (`createPenPairing({native})`: pair, pairRequest, closePairing, and the Checking probe
  through `openSocket(purpose "pairing")` + `closeSocket` in `penPairing.ts`);
  `features/cloud/mobileOAuth.ts` (start/poll device login), `features/cloud/mobileAppleSignIn.ts` (Apple exchange),
  `features/cloud/mobileCloudSession.ts` (`MobileAccountRoomBridge`: newIdentity, signPubFromKey, subscribe, update, stop,
  room events, requestAccountPhoneAdmit), `features/connection/MobileAccountSignInCard.tsx` and
  `features/qr-approval/qrApprovalContext.ts` (room key fetch; the latter also `noisePubFromKey`),
  `features/agent-awareness/penPushRuntime.ts` (register/unregister), `connection/platform.ts` (`runAccountRoomSync`
  broadcasts network state to Go's active rooms).
- `packages/pen-protocol/src/client/pairingFlow.ts` `checking`: a thrown probe counts as not issued (`.catch(() =>
  ({issued: false}))`), so `ListedProbe`'s issued / not issued is a drop-in for the Go probe socket.
- `encodeSilentBadgeSync`/`decodeSilentBadgeSync` and `publishAccountRoomPresence`/`accountRoomSnapshot` have no caller in
  `apps/mobile/src`: wiring them would be built-but-unwired, so this slice leaves them out (Go keeps them; Phase 3 deletes
  them with Go).
- L2-S rules (`docs/design/devlog/2026-12-17-mobile-pen-services-switch.md`): a ticket is taken immediately before each
  dispatch; Rust only for a `rust` ticket; `stale` results are dropped; `fatal` latches the group; group code edits only
  its own Swift/Kotlin file; module state through a narrow helper (not needed here).
- Expo modules core 58.0.22: `StaticAsyncFunction` exists in Swift (`runOnQueue`) and Kotlin (`.SuspendBody`); the module's
  `channel` and event sink are `private` in `GoatPenRsModule.swift/.kt`, so the group derives the channel from the bundle /
  package id itself and sends events with the module's public `sendEvent`.
- Open #6258 (L1-E) edits `penPairing.ts` (type only), `penPairingPlatform.ts` (lazy Go bridge), `platform.ts`
  (`runAccountRoomSync`) and `ios/tests/SmokeMain.swift`. This slice keeps its edits in those files to a few lines; the
  routing lives in a new file.

## Decisions

1. **One UniFFI object** `PenPairingService` (constructor `new(config)`) in `pen_pairing_ffi.rs`, all exports synchronous
   (the crate invariant: zero async UniFFI exports). It owns a lazy 2-worker Tokio runtime (`goat-pen-pairing`), one
   `RelayWinnerCache`, a table of open pairing streams and a table of account rooms, ids from a counter (`pp-<n>`, `ar-<n>`).
   Blocking methods `block_on` the runtime from the caller's thread (Swift dispatch queue / Kotlin IO dispatcher; never a
   runtime thread). Every export runs under `catch_unwind`; a caught panic and an internal failure are the error code
   `ERR_PEN_RS_FAULT`. `shutdown()` stops every room, closes every stream and shuts the runtime down (off-runtime thread).
   Separate from `PenTransportManager`: pairing does not build the machine transport (the module comment already says
   pairing never constructs one), and the two never share state.
2. **Config** `PenPairingConfig { channel, pq_mode, enforce_relay_allowlist, allow_loopback }`; production: the app's
   channel, PQ prefer, allowlist enforced, loopback false. `allow_loopback` (tests only) turns on loopback direct dials,
   `LoginPolicy.allow_loopback_http` and `RelayCredentialPolicy.allow_loopback_http` together.
3. **Exports** (inputs as strings/records; secrets decoded into `Zeroizing` right away and never logged or put in errors):
   `pair_open(dial, invite_secret_b64) -> {pairing_id, code, sas_b64, handshake_hash_b64}`;
   `pair_request(pairing_id, method, path, body, timeout_ms) -> {status, body}`; `pair_close(pairing_id)`;
   `pair_probe(dial, ws_path) -> bool`;
   `start_device_login(noise_key, login_url, provider, device_name, timeout_ms) -> json`;
   `poll_device_token(noise_key, login_url, device_code, timeout_ms) -> json`;
   `sign_in_with_apple(noise_key, login_url, device_name, identity_token, authorization_code, nonce, timeout_ms) -> json`;
   `request_account_phone_admit(dial, assertion_json, device_name, platform) -> json`; `fetch_account_room_key(dial) -> json`;
   `subscribe_account_room(noise_key, account_id, room_key_b64, relay_url, entitlement, events) -> room_id`;
   `update_account_room_network_state(room_id, state)`; `stop_account_room(room_id)`;
   `register_push_device(...) -> {device_id, status_code, registered, registered_at_ms}`; `unregister_push_device(...)`;
   free functions `pen_pairing_new_identity()` and `pen_pairing_identity_from_noise_key(noise_key)` (node id, noise pub,
   sign pub; the new one also the noise key). JSON answers are byte-for-byte the Go bridge shapes (`to_bridge_json`).
   `dial = PenServiceDial { node_id, remote_noise_pub_b64, local_noise_key_b64, relays, direct, service, timeout_ms }`.
   Room events go to a foreign trait `PenAccountRoomEvents { on_presence(room_id, json), on_state(room_id, state),
   on_error(room_id, message) }`; a room whose sink errors or panics is not stopped by that (Go drops a failed emit).
4. **Errors**: one `PenServiceError::Failed { code, message }` whose `code` is the JS code Go used, so Swift/Kotlin only
   reject with it: dial failures map like `go/refused.go` (`ERR_PEN_REFUSED` + `ERR_PEN_UNLISTED:` / `ERR_PEN_UNREGISTERED:`
   only from the authenticated refusal reason, `ERR_PEN_OVER_CAP`, else `ERR_PEN_OPEN`); `ERR_PEN_PAIR_REQUEST`,
   `ERR_PEN_ACCOUNT_LOGIN`, `ERR_PEN_APPLE_SIGN_IN` (one opaque message), `ERR_PEN_ACCOUNT_ROOM`, `ERR_PEN_PUSH`,
   `ERR_PEN_INVALID_ARGUMENT`, `ERR_PEN_RS_FAULT` (panic / internal), `ERR_PEN_RS_SHUT_DOWN`. Messages come from the core's
   `Display`, which the core already keeps free of URLs, bodies, tokens and keys; FFI-made messages name no input value.
5. **Native group files**: `GoatPenRs+Pairing.swift` / `GoatPenRsPairing.kt` raise `rustVersion` to 1 and declare the three
   events `onPairingAccountRoomPresence|State|Error` in the group descriptor. Static async functions (`pairOpen`,
   `pairRequest`, `pairClose`, `pairProbe`, `startDeviceLogin`, `pollDeviceToken`, `signInWithApple`,
   `requestAccountPhoneAdmit`, `fetchAccountRoomKey`, `subscribeAccountRoom`, `updateAccountRoomNetworkState`,
   `stopAccountRoom`, `registerPushDevice`, `unregisterPushDevice`, `newIdentity`, `identityFromNoiseKey`) on a concurrent
   queue (Swift) / `Dispatchers.IO` (Kotlin), because `pairRequest` holds a 35 s long poll. The dictionary <-> record
   mapping lives in a new Expo-free `ios/GoatPenPairingBridge.swift` (so the Swift 6 smoke can compile it) and in the Kotlin
   group file. One service per module instance: the bridge keeps a process holder with a weak owner; a new module
   instance (JS reload) shuts the previous service down before making its own, and an event for a module that is gone
   stops that room.
6. **JS facade** `apps/mobile/src/connection/penPairingServices.ts` (new): every call site goes through it. For each
   operation it takes `beginPenServiceOperation("pairing")` immediately before dispatch: a non-`rust` ticket runs Go (loaded
   lazily, only then); a `rust` ticket runs `GoatPenRs.Pairing` and settles `ok` / `error` (`fatal` for
   `ERR_PEN_RS_FAULT` or a missing native function, which latches the group to Go for the rest of the run and the next
   launches). A `stale` settlement drops the result: the facade releases what it opened (closes the stream, stops the room)
   and rejects with `ERR_PEN_STALE`. Go is never loaded for a `rust` ticket.
7. **Handles are bound to their activation** (N1): a Rust pairing stream remembers the activation it opened under; each
   later `pairRequest` takes a ticket and, when that ticket is not `rust` or belongs to another activation, closes the
   stream and rejects (`pairingFlow` then goes to Checking, which probes under a new ticket). Releasing (`closePairing`,
   `stopAccountRoom`) never takes a ticket: it always reaches the backend that owns the handle, whatever the switch says.
   The Checking probe: `openSocket` with purpose `pairing` routes to `pairProbe`; issued resolves a synthetic socket id
   (`rs-probe-<n>`, already closed by Rust with 1000) whose `closeSocket` is a no-op; not issued rejects (counted as not
   issued by `pairingFlow`). Other `openSocket` purposes never reach this facade.
8. **Account rooms are virtual handles** `acct-room-<n>` mapped to the current backend room. Rust rooms suspend when the app
   goes to the background (the facade's own AppState listener: stop the Rust room, keep the handle; the switch retires the
   activation at the same edge) and restart when it returns to the foreground or on the next network update, each restart
   under a fresh ticket, so it lands on Rust under the new activation or on Go after a latch (the failback). The facade keeps
   the subscribe parameters only while the handle lives and drops them on `stopAccountRoom` (sign-out stops the room first).
   Rust room events reach JS listeners only while that Rust room is the handle's current one and not suspended.
   `updateActiveAccountRoomsNetworkState` broadcasts to the facade's rooms; `platform.ts` calls it next to the Go broadcast.
9. **Call-site edits** are one-line swaps of the native source: `penPairingPlatform.ts` (`native: routedPairingNative`),
   `mobileOAuth.ts` (default start/poll), `mobileAppleSignIn.ts` (`exchange`), `mobileCloudSession.ts` (default
   `loadBridge`), `MobileAccountSignInCard.tsx` and `qrApprovalContext.ts` (room key; identity), `penPushRuntime.ts`
   (`loadNative`), `platform.ts` (room network broadcast). Input validation stays where it is (the Go wrappers validate for
   Go; the facade validates the same shapes before Rust, reusing the Go wrappers' rules).

## Files

- New: `crates/goat2-client-ffi/src/pen_pairing_ffi.rs` (+ its tests `crates/goat2-client-ffi/tests/pen_pairing_ffi.rs`),
  `lib.rs` one line (`mod pen_pairing_ffi; pub use pen_pairing_ffi::*;`), `crates/goat2-client-ffi/Cargo.toml` only if a
  dev-dependency is missing.
- Native: `ios/GoatPenRs+Pairing.swift`, new `ios/GoatPenPairingBridge.swift`, `android/.../GoatPenRsPairing.kt`, new Swift
  smoke `ios/tests/PairingSmoke.swift` (one call in `SmokeMain.swift`), `scripts/generate-bindings.sh` (compile the two new
  Swift files in `--check`).
- JS: new `apps/mobile/src/connection/penPairingServices.ts` + `penPairingServices.test.ts`; call-site lines above.
- This devlog; `apps/mobile/modules/goat-pen-rs/README.md` one paragraph (Pairing group functions).

## Tests (failure first)

1. Rust (`cargo test -p goat2-client-ffi --test pen_pairing_ffi`, real servers where the core already has a harness):
   pairing over a real goat2-pen daemon + relay (reuse `tests/pen_go_support` and the L2-A program adapter): `pair_open` ->
   code equals the daemon's SAS, `pair_request` POST 202 / GET 200, `pair_close` fails a later request, `pair_probe` issued
   for a listed key and false for an unlisted one, `fetch_account_room_key` JSON; error mapping (refused -> `ERR_PEN_REFUSED`,
   unlisted marker only from the authenticated reason); in-process (no network): invalid base64 keys and short keys refused
   without echoing the value, unknown pairing/room ids, `shutdown` refuses later calls, a panic in a room event sink does not
   poison the service, identity helpers equal the core vector 05 identity, push against a loopback HTTP fake (allow_loopback)
   returns the record and maps a 403 to `ERR_PEN_PUSH` without the token, login start/poll against a loopback fake, the room
   subscribe/stop against the core's in-process WebSocket peer or the real relay. Each test calls the sync API from a plain
   thread (never inside a runtime).
2. Swift 6 smoke (`generate-bindings.sh --check`): the bindings compile with `GoatPenPairingBridge.swift`; identity helpers;
   option-dictionary decoding refuses missing fields; an unknown pairing id rejects with its code; `version` is 1.
3. JS (`penPairingServices.test.ts`, vitest, mocked native modules): default config -> every call reaches Go and
   `GoatPenRs` is never touched; group `rust` + `version() = 1` -> pairing (pair, requests, close, probe), login start/poll,
   Apple, admit, room key, room subscribe/update/events/stop and push register/unregister all reach Rust and the Go loader
   is never called; `version() = 0` (OTA on an older binary) -> Go; a fatal Rust fault latches and the next call goes to Go;
   two pending launches latch (switch rule) and the facade serves Go; N1: a background between dispatch and answer makes the
   result stale (stream closed, room stopped, `ERR_PEN_STALE`), a pairing stream from a retired activation is closed on its
   next request, a Rust room suspends on background and restarts under a new ticket on foreground (on Go when latched), and
   events of a stopped Rust room are dropped. Plus the existing suites of every touched call site.

## Verification floor

`cargo test --locked -p goat2-client-ffi`; `cargo clippy -p goat2-client-ffi -p goat2-mobile-transport --all-targets --locked
-- -D warnings`; `cargo fmt --all -- --check`; `apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --check`
(determinism, `check-apple-deps` x3, Swift 6 smoke); vitest for `penPairingServices.test.ts` and the touched call sites'
suites (`penPairing`, `mobileCloudSession`, `mobileOAuth`, `mobileAppleSignIn`, `penPushRegistration`, `platform`,
`penServicesSwitch`, `serviceGroups`); `pnpm --filter @goat/mobile typecheck`; `pnpm lint:oxlint`; `pnpm check:ratchets`;
`node scripts/check-discipline.ts origin/goat2`; `git diff --check`. Astra 6.3 (high/default) plan review and code review,
0 P0 / 0 P1.

NOT RUN (planned, coordinator): iOS simulator QA (`GOAT Dev iPhone` Release Hermes with the group on Rust), Android Gradle
compile and unit tests (no kotlinc / Android SDK on this lane machine), real-device login against the production login service.


## Plan review round 1 (Astra 6.3 high/default, FAIL: 5 P1, 3 P2) and the plan changes

Every item is taken; the decisions above stay unless amended here.

- **P1-1 retirement paths.** The facade cannot see a fatal settle of another operation or a reload retirement through
  AppState. `penServicesSwitch.ts` gains two read-only exports (additive; no persisted format or existing behavior
  changes): `isPenServiceActivationCurrent(group, activationId)` and `subscribePenServiceRetirements(listener(group,
  activationId, reason))`, `reason` one of `background` | `reload` | `fatal`, called from `emit()` after the state change
  like the counters. Every Rust handle (pairing stream, account room) records the activation it opened under. On a
  retirement the facade releases that group's Rust handles at once (stream closed, room stopped, its queued events
  discarded), and every later result or event of a released or non-current handle is dropped. Tests: a fatal settle of an
  unrelated pairing operation, reload retirement with and without `restore()`, a stale fatal, late queued events.
- **P1-2 zero Go.** The facade becomes the only account room network broadcaster: `platform.ts` calls
  `updateRoutedAccountRoomsNetworkState`, which reaches each room on the backend that owns it (Go is loaded only when a Go
  room exists). The machine identity read after a lost 200 or an account approval (`penPairingPlatform.ts
  readMachineIdentity`, a `PenSocket` with purpose `pairing`, which `penSocket.ts` never sends to Rust) gets a Rust path:
  FFI `pair_read_first_frame(dial, ws_path, timeout_ms) -> text` (listed dial, inner WebSocket upgrade, the first text
  frame, close 1000); the facade's `readIdentity` feeds it to the unchanged `readPhoneHello` and keeps the refusal codes
  (`ERR_PEN_REFUSED: ERR_PEN_UNLISTED:`) that `identify` reads. Boundary: the compiled relay list (`penRelays.ts
  loadPenRelays`) and the network path observation (`subscribePenNetworkPath`) move off Go in #6258 (L1-E, files this lane
  must not edit). The zero-Go tests inject the relay list (`createPenPairing`'s `relays` option) and make every GoatPen
  loader throw for the pairing controller (pair, lost 200 + Checking + identity read, account approval), login, Apple,
  admission, room key, the room with network changes, and push.
- **P1-3 room restart and credentials.** The facade keeps no credentials. A Rust room that is released (retirement) or a
  subscribe whose result is stale leaves a suspended virtual handle; the bridge gains `onAccountRoomEnded(roomId, cb)`
  (early events buffered like the others), raised once per suspension: at once for a `fatal` or `reload` retirement while
  in the foreground, and for `background` on the next foreground or network update. `mobileCloudSession` answers it with
  its existing fenced `startAccountRoomIfProvisioned()` (sessionGen and roomOpGen checks, keychain re-read, stop of the
  old handle), so a restart after sign-out or behind a newer start never subscribes. `stopAccountRoom` tombstones the
  virtual handle synchronously (no event after it), releases its backend room, and resolves even when the handle is
  suspended; a backend stop failure rejects with the virtual id kept for the session's existing retry. Tests: sign-out
  during a restart, duplicate foreground notifications, a failed stop and its retry, background during the initial restore.
- **P1-4 native lifetime.** `GoatPenRsModule` `OnDestroy` (Swift and Kotlin) calls one narrow group helper
  `pairingTeardown()` (one line each; the module file is shared, the helper lives in the Pairing file). The Rust service's
  `shutdown()` closes admission atomically, wakes every in-flight dial through one service cancel (`Notify` +
  flag passed to every dial) and every blocking call (`select!` on the shutdown signal), releases a handle that an open
  or subscribe returns after it, drains both tables outside the lock, stops rooms, and shuts the runtime down off its
  workers with a bound. No lock is held across `block_on`, a callback or `stop()`. The room event adapter wraps each
  foreign call in `catch_unwind` (the core calls listeners on a spawned task). Tests: shutdown during an open, during a
  held poll and during a callback; calls after shutdown fail `ERR_PEN_RS_SHUT_DOWN`.
- **P1-5 early room events.** Native emits with the Rust room id, which the service allocates before `subscribe` starts
  the callbacks. The facade installs its GoatPenRs listeners once, before the first subscribe, buffers per Rust id (64
  events per id, 16 ids, oldest dropped) until the subscribe resolves, then moves them to the virtual handle, whose queue
  drains when a JS listener registers (the Go `index.ts` semantics). Queues of released or retired rooms are discarded.
  Tests: events before the subscribe resolves and before each listener registers.
- **P2-6 error allowlist.** Errors are mapped from typed variants to constant messages; the refusal markers come only
  from an authenticated `unlisted` / `unregistered` reason; peer text, JSON parse errors, OS error text and panic payloads
  never cross. Push keeps `push: <op> answered <status>` (the registrar logs the status only). Apple is one opaque
  message for every failure. A sentinel test covers every error and event path.
- **P2-7 handles and settlement.** A handle's backend is fixed when it opens; later operations on it go to that backend
  without a new ticket (a Go handle stays Go; a Rust handle must still have a current activation, checked before and after
  the call). Tickets are taken only where the backend is chosen (open, subscribe, stateless calls, the identity read,
  the probe), each settled exactly once; only `processed` keeps a result. Release is unconditional and idempotent.
- **P2-8 verification.** `zeroize` becomes a direct dependency of `goat2-client-ffi`. Tests add the admission JSON shape
  and SAS code, identity generation/restoration equality, timeout bounds (1..=120000 ms) and propagation, the Apple
  failure matrix. A linked Hermes check of `GoatPenRs.Pairing.version()` and one async call/event on both platforms is
  NOT RUN here (coordinator simulator and Gradle QA).
- **GOAT 1 parity note.** Only an error after the post-202 marker leads to Checking; before it the attempt is not paired
  (`pairingFlow.ts` unchanged; decision 7 reads that way).
## Plan review round 2 (Astra 6.3, continueFrom: FAIL, 2 open + 1 new P1) and the plan changes

Round 2 closed P1-1, P1-4, P1-5, P2-6 and P2-8. Changes for the rest:

- **P1-2 relay list under a machine transport rollback.** At #6258's head `loadPenRelays` reads Go whenever the Rust
  direct-hint store is not claimed (machine transport rolled back, or hint start failed), independent of the pairing
  group. The Pairing class gets its own `compiledRelays()` (FFI `PenPairingService::compiled_relays()`, the channel's
  checked-in list from `pen::wire::compiled_relays`, the same files Go reads), and the facade hands `createPenPairing` a
  `relays` provider that takes a pairing ticket: Rust list on a `rust` ticket, `loadPenRelays` otherwise. Test: pairing on
  Rust with no Rust hint owner and every GoatPen loader throwing.
- **P1-3 restart timing.** A suspended room asks for a restart (`onAccountRoomEnded`) only when the app is active and no
  reload retirement is pending: on the AppState `active` edge, on the switch's `restored` notification while active, and
  at once only for a `fatal` retirement while active (the genuine failback to Go). Network updates while backgrounded or
  during a reload only record the state. The switch export becomes `subscribePenServiceLifecycle(listener)` with events
  `{kind: "retired", group, activationId, reason}`, `{kind: "reloading"}` and `{kind: "restored"}` (the last two from
  `retirePenServicesForReload` and its `restore()`), plus `isPenServiceActivationCurrent`. Tests: offline while
  backgrounded, reload rejected then restored, each ending in no Go subscription and exactly one fresh Rust subscription.
- **New P1 fatal on handle operations.** Every non-release operation on a Rust handle (`pairRequest`, a room network
  update) takes its own ticket: it must be `rust` with the handle's activation, otherwise the ticket is settled (`error`
  for a `rust` ticket, plain for a fallback one), the handle is released and the call rejects `ERR_PEN_STALE`. A matching
  ticket dispatches and settles exactly once (`fatal` for `ERR_PEN_RS_FAULT` or a missing native function, which latches the
  group at once); a `stale` settlement drops the result. Operations on a Go handle take no ticket (a Go handle stays on
  Go for its life, so a later `rust` ticket never sends it to Rust). Release stays ticketless and idempotent. Tests: a
  fault in a current `pairRequest` latches the group, a fault in a retired request latches nothing.
## Plan review round 3 (Astra 6.3, confirmation: fatal on handle operations CLOSED, 2 P1 narrowed) and the changes

- **P1-2.** Two more production callers load the relay list before pairing: `features/connection/IncomingPenLinkCard.tsx`
  (deep-link inspection) and `features/connection/penHubPairing.ts` (route invitation check). Both take the facade's
  ticketed `loadPairingRelays()` instead of `loadPenRelays()`; tested with pairing on Rust, no Rust hint owner and every
  GoatPen loader throwing.
- **P1-3.** Restart eligibility is checked again where the subscription is dispatched: a subscribe whose ticket falls back
  for `background` or `reloading` while the group is launched on Rust never starts a Go room; it returns a suspended
  virtual handle that asks for a restart on the next eligible edge (active, restored). Fallbacks for other reasons (latch,
  storage, exhausted, native missing, default) are real failbacks and start Go. Test: a restart whose credential reads are
  held while the app backgrounds (and, separately, while a reload retires), then released: zero Go subscriptions and
  exactly one Rust subscription after the next active edge.

These two narrowed items are confirmed in the code review (the repository's review rules cap plan rounds).
## Build record (B) and deviations from the plan

Files as planned, plus these, each for a stated reason:

- `crates/goat2-client-ffi/src/pen_pairing_ffi.rs` (service and exports) with `pen_pairing_ffi_records.rs` (UniFFI records and
  the error) and `pen_pairing_ffi_errors.rs` (the error allowlist, input decoding, the admission JSON and their unit tests),
  joined by `#[path]` like `pen_direct_hints_ffi.rs`: one file was 1370 lines, over the 1000-line ratchet. `lib.rs` gains
  one line (`pub mod pen_pairing_ffi;`); `Cargo.toml` makes `zeroize` a direct dependency (round 1 P2-8).
- The error is `PenServiceError::Failed { code, detail }`: UniFFI's Kotlin error class overrides `message`, so a field
  named `message` would not compile there.
- `PenPairingService::compiled_relays()` (round 2 P1-2) and `pair_read_first_frame` (round 1 P1-2) are exports beside the
  planned ones. Badge sync, `publishAccountRoomPresence` and `accountRoomSnapshot` stay out (no app caller).
- The L2-A-core real-server harness moved verbatim from `crates/goat2-mobile-transport/tests/svc_l2a_interop.rs` to
  `tests/svc_l2a_support/mod.rs` (items made `pub`), so `crates/goat2-client-ffi/tests/pen_pairing_ffi.rs` drives the same
  daemon program. One opt-in addition: `Program::first_frame` sends a text frame after a listed client's inner upgrade
  (the identity read); unset, the program behaves as before.
- Each `GoatPenRs.Pairing` function takes one options object and settles its promise itself (Swift `Promise` argument,
  Kotlin `AsyncBody` with `Promise`): Expo wraps a thrown error in `FunctionCallException`, which would replace the Go
  bridge's codes (`ERR_PEN_REFUSED`, ...) that JS reads. The dictionary mapping lives in the Expo-free
  `ios/GoatPenPairingBridge.swift` (compiled by the Swift 6 smoke) and in `GoatPenRsPairing.kt`; calls run on a concurrent
  queue / cached pool (a pairing long poll holds 35 s). `GoatPenRsModule` OnDestroy gains one line each
  (`pairingTeardown()`); a per-module owner (weak keys) refuses a torn-down instance's later calls.
- The switch gains `isPenServicesForeground()` and an `active` lifecycle event besides the planned exports, so the facade
  imports neither `react-native` nor `expo` (a top-level import broke every suite that reaches it: `__DEV__` and Flow
  parse failures). The facade resolves GoatPenRs and GoatPenAppleSignIn through the existing `loadExpo()` once, before
  its first ticket; without an Expo runtime it finds no module and Go serves the call.
- `penPairing.ts` gets exactly #6258's type change (`PenPairingNative`), so the two branches agree on those lines.
  `platform.test.ts` maps the room broadcast mock to the facade; `mobileAppleSignIn.test.ts` gives its Apple module
  through `loadExpo`. `mobileCloudSession.ts` stays at 996 lines (ratchet).

Tests were written with each step; failure is shown by mutation (each made the named test fail, then was reverted):

| Invariant | Mutation | Failing test |
|---|---|---|
| a stale result is dropped and released | keep it unless `duplicate` | `drops a pairing stream that opened while its activation retired` |
| a temporary refusal never pins Go | only `exhausted` suspends | `never starts a Go room for a Rust group that refuses only for now` |
| early room events | drop the pre-resolve buffer | `delivers room events sent before the subscribe resolved` |
| fatal fails back at once | no restart on `fatal` | `fails a room back to Go at once when an unrelated operation latches` |
| restart waits for a reload's restore | ignore `reloading` | `waits for a reload's restore before asking a room to restart` |
| the session restarts on `ended` | ignore it | `restarts a suspended room once on Rust after the app returns` |
| fatal is announced | no `retired/fatal` event | `names every retirement of a current activation with its reason` |
| shutdown ends a held call | no shutdown `select!` | `shutdown_ends_a_held_call_and_refuses_every_later_one` |
| a failing sink is contained | no `catch_unwind` | `room_events_carry_their_room_id_survive_a_failing_sink_and_end_at_stop` |
| markers only from the authenticated reason | match relay text | `refusal_markers_come_only_from_the_authenticated_reason` |

Two guards survive their mutation because a first guard already holds: the activation check on a stream request and on
a room event (the retirement listener releases the handle before either runs). Both stay as second guards.
## Code review round 1 (Astra 6.3 high/default, FAIL: 4 P1, 3 P2) and the fixes

The two narrowed plan P1s were confirmed CLOSED (relay list through `loadPairingRelays` at all three callers; a
`background`/`reloading` subscribe ticket waits suspended). Fixes, each with a regression test that fails on the reviewed
facade (`5175cc247e18`, 9 of 9 run against it) and passes after:

1. P1 a subscribe that completes after an active edge, a restore or an unrelated fatal never asked for its restart: one
   `awaitRestart` path for every stale or retired outcome (success or rejection) keeps the live virtual handle, releases the
   native room and asks for the restart at once when eligible (buffered until the listener registers). Tests: background
   then active, reload then restore (rejection), unrelated fault (success).
2. P1 a failed Rust room stop lost its native id: the handle keeps a credential-free record (backend, native id) until a
   stop succeeds, so the session's retry reaches it; a failed stop of a released or stale room joins `rustRoomsToStop`,
   retried at every lifecycle edge, subscribe and network update. `mobileCloudSession` releases `activeRoomId` when its stop
   fails, so its pending-stop retry (which skips the live room) reaches that room too. Tests: retry with the same id, retry at
   the next lifecycle edge.
3. P1 reentrant switch notifications: `routed`, `onHandle` and `startRoom` check `isPenServiceActivationCurrent` right
   before dispatching Rust and again after the success settlement before publishing a handle (a settlement's subscriber
   may retire it). Tests: a counters subscriber that backgrounds the app while the ticket is issued (no Rust dispatch), and
   while the subscribe settles (room released, restart asked).
4. P1 native setup outside the ticket: GoatPenRs event installation runs inside the subscribe's ticket; a missing emitter
   or a throwing `addListener` is `ERR_PEN_RS_FAULT` (partial listeners removed), which latches the group and starts the room
   on Go at once. `newIdentity`, `identityFromNoiseKey` and `compiledRelays` are promise-based on both platforms, since a
   synchronous Swift throw reaches JS as `UnexpectedException` without the code. Test: missing and throwing emitter.
5. P2 `closePairing` on a Rust stream awaits the native close and reports its failure (as GoatPen's close); retirement
   releases stay best effort. Test added.
6. P2 `PenPairingOpened` and `PenPairingResponse` `Debug` redact the code, SAS, hash and body; every secret input (noise
   key, the dial's key via `take_dial_key`, invite secret, pairing body, device code, Apple token, code and nonce, assertion,
   room key, entitlement, push token) goes into `Zeroizing` on the export's first line; the admission request's assertion is
   zeroized after the call, success or not.
7. P2 the controller test now runs the production `readPhoneHello` on a protocol-versioned `phone_hello`. The active
   pairing screen's network observation (`penPairingPlatform.ts subscribePenNetworkPath`) still loads GoatPen until #6258's
   shell lands; merging this branch with #6258 keeps its shell lines.
## Code review round 2 (Astra 6.3, continueFrom: PASS, 0 P0 / 0 P1) and fix-forward

All four round-1 P1s and P2-5 CLOSED; the reviewer reran its 10 in-memory probes against the fixed facade, all passing.
P2-6 had two gaps left, fixed here: `pen_pairing_identity_from_noise_key` wraps its key in `Zeroizing` first, and the
admission request sits in an `AdmitRequestGuard` that zeroizes its assertion on drop, a panic's unwinding included. P2-7
stays as stated (the pairing screen's network observation is #6258's shell after the merge below).

Rounds: plan 3 (FAIL 5 P1 -> FAIL 2+1 P1 -> 1 closed, 2 narrowed and closed in code review round 1), code 2 (FAIL 4 P1 / 3 P2 ->
PASS). Every P1 has a regression test that failed before its fix.

## Merge with goat2

`origin/goat2` moved to `5dceda2214` (#6258 L1-E landed among others). Merged once (no rebase): `penPairingPlatform.ts` keeps the
facade's pairing native, relay provider and identity read (the facade loads GoatPen only for a fallback ticket or a Go
room, which is what #6258's `lazyPairingNative` protected) and #6258's shell network observer; `platform.ts` keeps the
facade broadcast in place of #6258's `penNativeRequested()`-gated Go call (the facade asks Go only for its Go rooms).
`SmokeMain.swift`, `GoatPenRsModule.swift/.kt` and `penPairing.ts` merged cleanly. The route screen harness
(`test-support/ConnectionsNewRouteScreen.harness.tsx`) mocks the facade's relay provider like it mocks `loadPenRelays`.

## Check record (C) at 9f89272727

- `cargo test --locked -p goat2-client-ffi`: every binary green, 115 tests (`pen_pairing_ffi` 6, lib 11 including the 3
  pairing unit tests, `pen_go_interop` 10, ...). `cargo test --locked -p goat2-mobile-transport --test svc_l2a_interop`: 6
  passed (moved harness).
- `cargo clippy -p goat2-client-ffi -p goat2-mobile-transport --all-targets --locked -- -D warnings`: clean.
  `cargo fmt --all -- --check`: clean.
- `apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --check`: deterministic, `check-apple-deps` passed for
  aarch64-apple-ios, -ios-sim and -darwin, Swift 6 smoke passed (with #6258's compiled relays smoke and `PairingSmoke`).
- vitest over every touched or related suite (pairing, services switch, platform, penShell, penRelays, penSocket*,
  penTransportSwitch, penDirect*, penHttpTunnel, cloud, push, QR approval, every features/connection suite, startup graph,
  app updates, service groups, goat-pen module): 47 files, 850 tests passed. `hubEnvironment.test.ts` and
  `useRetryEnvironment.test.tsx` fail to load (`reading 'config'`), and fail the same way with goat2's version of every
  mobile file this branch changes: a base failure.
- `pnpm --filter @goat/mobile typecheck`: one error, `src/features/goat-bot/goatBotFace3d.ts:159` (the `connecting` face state
  #6249 added is missing from #6260's art table); that file is untouched here and the error is on `origin/goat2` itself.
- `pnpm lint:oxlint`, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2` (0 findings), `git diff --check`:
  pass.
- Load proof (AGENTS.md, lane Mac Studio, never the owner's laptop): `pen_pairing_ffi` and `svc_l2a_interop`, 50 runs each with
  `RUST_TEST_THREADS=4` and 16 busy cores: 0 failures; every busy loop reaped by the script's trap.

NOT RUN: the Expo Swift group file and all Kotlin are not compiled here (no Expo pod build, no kotlinc or Android SDK on this
lane machine); iOS simulator QA with the group on Rust (Release Hermes, `GOAT Dev iPhone`) and its PR Evidence screenshot;
Android Gradle `:goat-pen-rs:compileDebugKotlin :goat-pen-rs:testDebugUnitTest`; a sign-in against the production login service.
The coordinator runs these.
## Second merge with goat2 (L2-B-wire #6272, P1-0 #6279, #6277)

Merged `origin/goat2` `62b313f8f6` once (no rebase). Conflicts: `crates/goat2-client-ffi/src/lib.rs` keeps both modules
(`pen_http_media_ffi`, `pen_pairing_ffi`); `Cargo.lock` keeps L2-B's `url` edge; the auto-merged
`crates/goat2-client-ffi/Cargo.toml` declared `zeroize` twice (both lanes added it), so one entry stays with both reasons in
its comment. L2-B's read-only `penServiceActivation()` sits beside this lane's switch exports; `SmokeMain.swift`,
`generate-bindings.sh` and `GoatPenRsModule` keep this lane's lines (L2-B adds none there). Bindings regenerated from the merged
library. Gates on the merged head: `cargo test --locked -p goat2-client-ffi` (134, both `pen_http_media_ffi` and `pen_pairing_ffi`),
`svc_l2a_interop` (6), clippy `-D warnings` on both crates, `cargo fmt --all -- --check`, `generate-bindings.sh --check` (deterministic,
`check-apple-deps` x3, Swift 6 smoke), `pnpm --filter @goat/mobile typecheck` exit 0 (#6277 fixed the base error), vitest 51
files with 874 tests passed (`hubEnvironment` and `useRetryEnvironment` still fail to load, the same with goat2's own files),
oxlint, `check:ratchets`, `check-discipline` (0) and `git diff --check`.

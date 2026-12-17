# Mobile Go-to-Rust Phase 2, L2-D-wire: offline outbox v3 through UniFFI, GoatPenRs.Outbox and the JS factory

## Goal

Wire the pure Rust outbox core (`crates/goat2-mobile-transport/src/svc/outbox.rs`, L2-CD-core) to the phone:
UniFFI exports in `goat2-client-ffi` -> `GoatPenRs.Outbox` static functions (Swift and Kotlin, `version() = 1`) -> a JS
factory that implements the existing `OfflineOutboxFactory` / `OfflineOutboxNative` contract
(`apps/mobile/src/state/encrypted-approval-outbox.ts`) and dispatches every call through the `outbox` group of
`apps/mobile/src/lib/penServicesSwitch.ts`.

The `outbox` group stays `disabled` by default (L2-S): nothing changes for users until the group is configured `rust`
on a binary whose `GoatPenRs.Outbox.version()` is at least 1.

Classification: C4 (secret key material crossing a new FFI surface, a new native module surface, persisted sealed state,
switch/latch rules).

## Baseline and audit evidence

Baseline `origin/goat2` at `6c942b38b8` (2026-12-17, after #6243 L2-CD-core and #6253 L2-S).

- There is no Go JS bridge for the outbox. `apps/mobile/modules/goat-pen/go/offline_outbox.go` (package `penbridge`)
  wraps `mobile.OfflineOutbox` with ERR_* codes and JSON shapes, but neither `goat-pen` Swift nor Kotlin exposes it,
  and `openEncryptedApprovalOutbox` / `adoptEncryptedApprovalOutbox` are called only by their tests. That is why the
  L2-S fallback of `outbox` is `disabled`. This lane adds the first production implementation of the factory; no app
  screen opens an outbox yet (P9-2 left that unwired, see Open gaps).
- The JS contract (`encrypted-approval-outbox.ts:26-47`): `enqueueApproval(requestId, payload: Uint8Array, ttlMs, nowMs)
  -> sequence`, `leaseJSON(max, leaseMs, nowMs) -> {token, items:[{sequence, requestId, envelope (base64url)}]}`,
  `ack(token, csv, nowMs)`, `purge`, `pendingCount`, `exportSealedState(dekHex) -> base64`, `revoke(reason, nowMs) ->
  tombstone JSON`; factory `restore(sealed, dekHex)` rejects with code `ERR_SEALED_KEY_LOST` when the key does not
  open the state. Errors are read by `offlineErrorCode` (`error.code` or an `ERR_X:` message prefix).
- Go bridge shapes to keep (`offline_outbox.go:10-194`): the 14 ERR codes, `OpenDownlinkJSON` ->
  `{kind, requestId, sequence, payload?}` (payload base64url, absent for a grant), `LeaseJSON` above,
  `RecipientPublicKeyBase64` (unpadded base64url, "" once revoked).
- The phone identity: JS holds the Pen noise key (`penTransportBridge.ts:73`, `localNoiseKey`, optional
  `localSignKey`); `pen_transport_ffi.rs:1136-1160` builds `PenIdentity` with `from_phone_noise_key` (Go
  `pen/mobile/mobile.go:67-79`) or `from_seeds`. The outbox signs approvals with the same identity.
- Expo modules core 58.0.22: `Class { StaticFunction }` supports synchronous throwing static functions on both
  platforms (`ios/Api/Factories/StaticFunctionFactories.swift:20`, `ClassComponentBuilder.kt:216-298`, up to 6 args on
  Kotlin); coded errors are `Exception(name:description:code:)` (Swift) and `CodedException(code, message, cause)`
  (Kotlin), surfaced in JS as `error.code`.
- `penServicesSwitch.ts` admits a ticket per operation; a Rust ticket is only issued in the foreground or inside a
  current activation; background, reload, latch and fatal rules as in `2026-12-17-mobile-pen-services-switch.md`.

## Decisions

1. **One registry per module instance, in Rust.** `pen_outbox_ffi.rs` exports a UniFFI object `PenOutboxRegistry`
   (`handle -> Mutex<OfflineOutbox>`, at most 64 open, `ERR_OFFLINE_HANDLES_FULL`; handles are positive integers below
   2^53, never reused). `outboxDefinition()` (Swift and Kotlin) creates one registry and its static functions capture
   it (built on the first call that needs it, so a phone with the group off never constructs it; `version`, `close` and
   `closeAll` never build it), so a JS reload, which builds a new module instance, starts with an empty registry, and releasing the old module
   drops the old registry: Rust `Drop` drops every outbox and the core zeroizes its keys (Swift: ARC release;
   Android: the UniFFI cleaner when the old module is collected). Swift and Kotlin hold nothing else: every static
   function passes strings and JS numbers to one registry method and maps the one Rust error type to a coded JS error.
   Rust owns validation, encodings and codes, so both platforms behave the same and `cargo test` proves it. JS also
   calls `closeAll` once per JS runtime before its first Rust `create`/`restore`, in case a platform keeps the module
   instance across a reload.
2. **Synchronous calls.** Every `GoatPenRs.Outbox` function is a synchronous `StaticFunction`. The JS wrapper takes the
   ticket, calls native and settles in one JS turn, so an activation cannot retire between dispatch and settle (AppState
   events arrive between turns). Cost: work runs on the JS thread; the worst case (a full queue sealed or restored) is
   measured in a release-build Rust test and recorded under Verification.
3. **Strings and JS numbers at the boundary, bounded before decoding.** Every binary value crosses as unpadded base64url
   (keys, envelopes, payloads, the sealed state); the data key as 64 hex digits (either case). Every number arrives as
   `f64` and Rust accepts only finite integers within +/-(2^53-1) in the expected range (`ERR_OFFLINE_INVALID`). Input
   lengths are checked before any decoding: options and identity JSON 4 KiB, downlink 96 Ki characters, payload the
   base64url length of 64 KiB (longer: `ERR_OFFLINE_PAYLOAD_TOO_LARGE`), sealed state `MAX_SEALED_STATE_CHARS`
   (longer: `ERR_OFFLINE_INVALID`, never a wipe), token 64, sequence list 256 entries, reason 1 KiB.
4. **Sequences stay exact in JS.** Every sequence Rust hands to JS is at most 2^53-1, checked in the FFI (no core
   change): a downlink header is decoded (`Header::decode`) and an unsafe sequence refused before the core opens or applies
   it; an `enqueue` that returns 2^53-1 or more (its successor could not be handed out) drops that outbox from the
   registry and is refused, so the in-memory change is discarded and the saved state stays the truth; a lease that would
   hand out an unsafe sequence is released and refused.
5. **Create generates the recipient key in Rust.** `create` takes the recipient P-256 scalar only for Go-parity tests;
   an empty or absent value makes Rust draw one from the OS CSPRNG (bounded retries, `Zeroizing` buffer), so the scalar
   never passes through JS. JS reads `recipientPublicKey` for pairing; the scalar lives only inside the sealed state.
6. **Secrets.** `zeroize` becomes a direct dependency of `goat2-client-ffi`. Decoded identity seeds, noise keys, the
   recipient scalar, the DEK, payload bytes and the downlink plaintext and its JSON are held in `Zeroizing` from decoding
   to drop. The strings UniFFI hands in and out (Swift, Kotlin and JS strings) are immutable managed memory and cannot be
   wiped, as with the Go bridge; the module says so. Error reasons are fixed texts; a test checks that no reason contains
   the input.
7. **Error codes** (one Rust enum `PenOutboxError::Failed { code, reason }`): the 14 Go codes one to one for
   `OutboxError`, plus `ERR_OFFLINE_HANDLE` (unknown or closed handle), `ERR_OFFLINE_HANDLES_FULL`,
   `ERR_OFFLINE_ENTROPY` and `ERR_OFFLINE_INTERNAL` (a Rust panic caught at the boundary, or an outbox whose lock a panic
   poisoned: that handle answers `ERR_OFFLINE_INTERNAL` from then on). Bad base64 of a downlink is `ERR_OFFLINE_INVALID`
   (Go bridge). `restore` validates the identity and the sealed length cap first (`ERR_OFFLINE_INVALID`, never a wipe),
   then a sealed value that is not base64url, a data key that is not 64 hex digits, a short input or a failed open are
   `ERR_SEALED_KEY_LOST` (fail closed, the store wipes); a decrypted state that does not parse stays
   `ERR_OFFLINE_INVALID`. Revoked handles keep Go's behavior: `release`/`purge`/`pendingCount`/`uplinkEpoch` 0,
   `recipientPublicKey` "", `revoke` returns the first tombstone, the rest `ERR_OFFLINE_REVOKED`.
8. **JS factory** `apps/mobile/src/state/penOfflineOutbox.ts`: `createPenOfflineOutboxFactory({ identity, native?,
   switch? })` returns `{ create, restore }` (`restore` satisfies `OfflineOutboxFactory`) producing handles that implement
   `OfflineOutboxNative` plus `recipientPublicKey`, `uplinkEpoch`, `openDownlink`, `commitDownlink`, `release`,
   `close`. Every call:
   - takes `beginPenServiceOperation("outbox")` immediately before dispatch. Not `rust`: the ticket is settled, no
     native or Go code runs, and the call rejects with `PenOutboxUnavailableError` (`code: "ERR_OFFLINE_UNAVAILABLE"`,
     `reason` = the ticket reason: `default`, `native-missing`, `latched`, `background`, `reloading`, ...).
   - `rust`: calls `GoatPenRs.Outbox.<fn>` and settles once: `ok` on success; `error` for a coded domain error
     (`ERR_OFFLINE_*` except INTERNAL, and `ERR_SEALED_KEY_LOST`); `fatal` for `ERR_OFFLINE_INTERNAL`, an uncoded native
     error or a missing native class or function (a broken binary): the group latches to `disabled`.
   - `stale` settlement (reachable only when a switch subscriber re-enters and retires the activation between admit and
     dispatch; handled and tested): the result or error is dropped, the native handle is closed and the wrapper is
     poisoned (`ERR_OFFLINE_STALE` on every later call); a stale `create`/`restore` closes the new handle and rejects
     `ERR_OFFLINE_STALE` even when native said `ERR_SEALED_KEY_LOST`, so a stale result never causes a wipe.
   - Teardown runs without a ticket: `close()` (idempotent) only drops the Rust handle, and `revoke()` on a non-Rust
     ticket closes the handle instead of calling Rust, then rejects. A latched or backgrounded group must still be able to
     drop keys.
   - `create` and `restore` read the phone identity only when the group launched on Rust (otherwise they take and settle a
     fallback ticket and reject without reading it), then take the ticket, call native and settle in one turn, so a
     background, reload or latch during the read dispatches nothing. A failed read is `ERR_OFFLINE_IDENTITY`, never a
     lost key, so it cannot trigger a wipe.
   - Native lookup is lazy (`requireOptionalNativeModule("GoatPenRs")?.Outbox`), so importing the module touches no
     native code and the startup module graph does not change.
9. **`encrypted-approval-outbox.ts`** (the wrapper):
   - `OfflineOutboxNative` gains an optional idempotent `close`; `EncryptedApprovalOutbox` gains `dispose()` (fences,
     closes native, idempotent); calls after it reject `OfflineOutboxClosedError` (`ERR_OFFLINE_CLOSED`).
   - A change whose sealed state could not be saved invalidates the outbox: the data key is fetched before the native
     change, and when export or save fails after `enqueueApproval` or `ack` changed the native state, the wrapper fences,
     closes the native handle and rethrows; every later call rejects `ERR_OFFLINE_CLOSED`; the owner reopens from the
     saved state (`openEncryptedApprovalOutbox`). An answer JS reported as failed can then never be delivered, and a
     queued one is always on disk. A save the store refuses with a tombstone keeps today's `refused` result.
   - `failClosed` closes the native handle in a `finally` around the wipe and the revoke, so a failed wipe or a thrown
     revoke still drops the keys.
   - One live wrapper per store and environment: `openEncryptedApprovalOutbox` and `adoptEncryptedApprovalOutbox` are
     serialized per environment, and each first stops the live wrapper from starting changes, waits for its change in
     flight (which still saves), closes it, and only then reads the disk. Two wrappers never overwrite each other's saved
     state, and a superseded one never sends. `deliver` runs the caller's `send` outside the change queue (lease in one
     queued step, ack and save in another), so reopening the environment from inside `send` cannot wait on itself; a
     wrapper superseded, revoked or closed during the send acks nothing and the lease runs out. A superseded wrapper's
     `failClosed` revokes through the live one, so the live native keys go too.
   - An open wrapper reads only the existing data key (new `store.existingDek`); a key that vanished fails it closed with
     `sealed-key-lost` before any change or send (checked before the lease and again before the ack), instead of sealing the queue under a fresh key (`ensureDek` stays for
     adoption, which creates it). A failed adoption closes the native handle it was given.
10. **Persistence cap.** `MAX_SEALED_STATE_CHARS` (`encrypted-offline-store.ts`) counts both encodings: the state JSON
    carries each uplink envelope (at most 66,112 bytes: 420-byte header with three 128-byte ids, signer, salt, nonce,
    64 KiB payload, tag, signature) as standard base64 plus up to 1 KiB of entry fields, 256 entries, plus 4 MiB for the
    replay and answer records; the sealed bytes (+28) are then base64url. The Rust FFI uses the same number, and a Rust
    test seals a full queue of maximum entries and checks that it fits.

## Files

- New `crates/goat2-client-ffi/src/pen_outbox_ffi.rs`; `src/lib.rs` (one `mod` and one `pub use` line);
  `Cargo.toml`/`Cargo.lock` (direct `zeroize`).
- New `crates/goat2-client-ffi/tests/pen_outbox_ffi.rs`.
- `apps/mobile/modules/goat-pen-rs/ios/GoatPenRs+Outbox.swift`, `android/.../GoatPenRsOutbox.kt`: `rustVersion = 1`, the
  registry and the static functions.
- New `apps/mobile/modules/goat-pen-rs/ios/tests/OutboxSmoke.swift`; `ios/tests/SmokeMain.swift` (one call) and
  `scripts/generate-bindings.sh` (compile the smoke file, check the staticlib exports the registry methods).
- New `apps/mobile/src/state/penOfflineOutbox.ts`, `penOfflineOutbox.test.ts`; edited `encrypted-approval-outbox.ts`
  (and its test) and `encrypted-offline-store.ts` (cap).
- This devlog.

Not touched: `GoatPenRs+{Pairing,HttpMedia,Sleep}.swift`, `GoatPenRs{Pairing,HttpMedia,Sleep}.kt`, `GoatPenRsModule`,
`penServicesSwitch.ts` (used as is), L1-E files, `goat2-mobile-transport/src/svc/*`.

## Failure-first tests

Written before the code, run red, then green:

- Rust (`tests/pen_outbox_ffi.rs`, real core, Go vectors from `goat2-mobile-transport/tests/fixtures/svc_l2cd/`): create
  with Go's scalar and host key opens the host crate's and Go's downlinks (the Go bridge's JSON shape, base64url
  payload), replay after commit is `ERR_OFFLINE_REPLAY`, tampering `ERR_OFFLINE_UNTRUSTED`; restore of Go's sealed state
  with the hex DEK gives pending 2, epoch 2 and Go's tombstone bytes on revoke, then Go's revoked behavior; wrong DEK,
  bad hex, bad base64 and truncation are `ERR_SEALED_KEY_LOST`; a bad identity is `ERR_OFFLINE_INVALID` before the sealed
  bytes are looked at; enqueue, lease JSON, ack, release, export and restore round trip with first reply wins across
  restore; the uplink signer is the identity's Ed25519 key (`from_phone_noise_key` without a sign key) and its signature
  verifies; generated recipient keys; strict create options; number checks; input length caps; an unsafe sequence in a
  downlink header refused before any change; handles never reused, the cap, `close_all`, two registries independent and
  dropping one closes its handles; error reasons never contain the input; a full queue of maximum entries exports within
  `MAX_SEALED_STATE_CHARS` and restores (timed in release).
- Swift 6 smoke (`OutboxSmoke.swift`, generated bindings and the real dylib): the Go vector round trip through the Swift
  registry, and the error carries the code.
- vitest:
  - `penOfflineOutbox.test.ts` (a fake `GoatPenRs.Outbox` with the registry's handle semantics, the real switch over an
    in-memory KV, a spy on the GoatPen (Go) loader): the default record rejects `ERR_OFFLINE_UNAVAILABLE` (`default`) with no
    native or Go call; configured `rust`, version 1, foreground runs adopt, answer, deliver, open (restore) and failClosed
    on `GoatPenRs.Outbox` only, the marker is written and cleared by the health window, `actual == success`; `version()` 0
    or missing gives `native-missing` with no outbox function called; background then foreground; a re-entering
    subscriber retiring the activation between admit and dispatch gives `stale`, closes and poisons; a stale restore that
    native answers `ERR_SEALED_KEY_LOST` does not wipe; `ERR_OFFLINE_INTERNAL` and an uncoded throw latch (persisted);
    coded domain errors do not; revoke on a latched group closes the handle; `closeAll` once per runtime; 65 open and
    dispose cycles stay under the cap.
  - the JS function names the factory uses equal the `StaticFunction` names in `GoatPenRs+Outbox.swift` and
    `GoatPenRsOutbox.kt` (static parse, like `serviceGroups.test.ts`).
  - `encrypted-approval-outbox.test.ts`: an unavailable or failing `ensureDek`, export or save after a change invalidates the
    outbox, the rejected answer is never leased again, reopening from disk works; failClosed closes the handle when the
    wipe or the revoke throws; `dispose` is idempotent.

## Verification floor

`cargo test --locked -p goat2-client-ffi`; `cargo clippy -p goat2-client-ffi -p goat2-mobile-transport --all-targets
--locked -- -D warnings`; `cargo fmt --all -- --check`; `apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh
--check` (determinism, `check-apple-deps` x3, Swift 6 smoke); vitest (`penOfflineOutbox.test.ts`,
`encrypted-approval-outbox.test.ts`, `penServicesSwitch.test.ts`, `serviceGroups.test.ts`, `startupModuleGraph.test.ts`);
`pnpm --filter @goat/mobile typecheck`; `pnpm lint:oxlint`; `pnpm check:ratchets`; `node scripts/check-discipline.ts
origin/goat2 HEAD`; `git diff --check`. Astra 6.3 (high, default tier) plan and code review, 0 P0 / 0 P1.

NOT RUN (planned, coordinator QA after the Draft PR, per the lane brief): Android Gradle compile and unit tests, and a
Hermes -> Expo -> Rust round trip on the iOS simulator and an Android emulator with the switch configured `rust`:
`GoatPenRs.Outbox.version() === 1`, create and `recipientPublicKey`, restore of the Go vector state
(`go_vectors.json` `outbox.sealedState` with its `dek`, which carries a granted uplink key), enqueue, export and restore, a wrong data key rejects
`ERR_SEALED_KEY_LOST` (JS wipes), an invalid identity rejects `ERR_OFFLINE_INVALID` (no wipe), no GoatPen (Go) module
call, and the default record rejects `ERR_OFFLINE_UNAVAILABLE`. This lane has no Kotlin toolchain, and the brief assigns
simulator QA to the coordinator.

## Verification

Pinned head: see the PR (the devlog commit itself is the last one before the push).

Failure first: `tests/pen_outbox_ffi.rs` was committed with the plan's API before the module existed and did not compile
(E0432, the 17 functions unresolved); `penOfflineOutbox.test.ts` failed to load before `penOfflineOutbox.ts` existed; the five
new lifecycle tests in `encrypted-approval-outbox.test.ts` failed (5 of 14) before the wrapper change. Mutations, each applied
alone, the named test run red, then reverted (final tree green):

| mutation | red test |
|---|---|
| downlink header sequence check off | `a_downlink_sequence_beyond_2_pow_53_is_refused_before_the_core_opens_it` |
| enqueue bound `>=` 2^53-1 relaxed to `>` | `sequences_stay_within_2_pow_53_minus_1_across_enqueue_lease_and_restore` |
| lease sequence check off | same |
| data key parsed before the identity in `restore` | `go_sealed_state_restores_with_the_hex_key_and_fails_closed` |
| failed save does not close the native outbox | 2 tests in `encrypted-approval-outbox.test.ts` |
| failClosed without the `finally` close | 1 test in `encrypted-approval-outbox.test.ts` |
| stale result does not close and poison | `penOfflineOutbox.test.ts` stale test |
| an uncoded native error settles `error` instead of `fatal` | latch test |
| a refused `revoke` keeps the handle | latch test |
| non-Rust tickets dispatched anyway | 4 tests in `penOfflineOutbox.test.ts` |
| a new open does not supersede the live wrapper | 2 ownership tests |
| an open wrapper makes a new data key (`ensureDek`) | 3 tests (key deleted while open, ack after key loss, dek failure) |
| no `invalid` check after the lease | `dispose during a lease stops the send` |
| identity failure rethrown as is | identity test (the `ERR_SEALED_KEY_LOST`-coded read would wipe) |
| identity read before admission | default-off test (identity called) and identity test |
| empty payload kept in the downlink JSON | `downlink_json_omits_an_empty_payload_like_go` |
| no key check before the lease | `a data key deleted before a delivery sends nothing` |
| ack step without the superseded/closed check | reopen-inside-send test (old delivery acks) |
| superseded `failClosed` not routed to the live wrapper | `a superseded wrapper's fail closed revokes through the live one` |
| identity read whatever the launch backend | default-off test (identity called) |
| no fence recheck between the lease step and `send` | `no send starts once a revocation landed, at any microtask after the lease` (red at 4 turns) |

Shown red against the previous implementation (`e69fc7ab7d`) instead of by mutation, because the fix is structural: the
reopen-inside-send test (the delivery never settles: deadlock) and the identity retirement test (create and closeAll
dispatched after a background, a reload and a latch).

Gates on the final tree:

- `cargo test --locked -p goat2-client-ffi`: every suite ok, including `pen_outbox_ffi` (13) and the module's unit tests (5).
- `cargo clippy -p goat2-client-ffi -p goat2-mobile-transport --all-targets --locked -- -D warnings`: clean.
  `cargo fmt --all -- --check`: clean.
- `apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --check`: deterministic, `check-apple-deps` ok on
  aarch64-apple-ios, -ios-sim and -darwin, the staticlib exports 72 `PenOutboxRegistry` method symbols, and the Swift 6
  smoke prints `smoke: outbox ok` (Go vector grant, enqueue, lease, ack, sealed export and restore, Go sealed state with
  Go's tombstone bytes, `ERR_SEALED_KEY_LOST` for a wrong key, `ERR_OFFLINE_INVALID` for a bad identity).
- vitest (`penOfflineOutbox`, `encrypted-approval-outbox`, `penServicesSwitch`, `serviceGroups`, `startupModuleGraph`,
  `encrypted-offline-store`, `revocation-wipe`, `penTransportSwitch`): 8 files, 264 tests passed.
- `pnpm --filter @goat/mobile typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2
  HEAD` (0 findings), `git diff --check`: clean.
- Worst case on the JS thread (decision 2), release build on an M-series Mac Studio, 256 approvals of 64 KiB with
  maximum ids: 30,551,402 sealed characters of the 36,031,184 cap; 256 enqueues 62 ms, export 103 ms, restore 31 ms
  (a phone is slower; a typical queue is a few small approvals).
- NOT RUN: Android Gradle compile and unit tests (no Kotlin toolchain on this machine); the iOS simulator and Android
  emulator round trip listed under Verification floor (coordinator QA after the Draft PR, required before Ready).

## Open gaps

- No app flow opens an outbox yet (P9-2 built the store and wrapper without a caller); pairing must still send
  `recipientPublicKey` to the host and route downlinks to `openDownlink`/`commitDownlink`. A later lane wires it.

## Review log

- 2026-12-18 Astra 6.3 (high/default) plan review round 1 at `5e79774833`: FAIL, 4 P1 and 3 P2. Taken: (P1) a change
  whose save fails invalidates and closes the native handle, and the data key is fetched first (decision 9); (P1) a
  per-module-instance registry dropped with the module, `dispose`, and a close in failClosed's `finally` (decisions 1
  and 9); (P1) the persistence cap recomputed for both encodings with a full-queue test, input caps before decoding,
  timing measured (decisions 3 and 10); (P1) native end to end: the Hermes/Expo round trip on both platforms is the
  coordinator's QA gate named under Verification floor, and locally the Swift smoke drives the real dylib through the
  generated Swift API while a vitest pins the JS, Swift and Kotlin function names. (P2) zeroization and redaction
  (decision 6), safe sequences (decision 4), Go's revoked behavior, re-entry and a stale key loss without wipe (tests).
- 2026-12-18 Astra 6.3 plan review round 2 at `3af8a2960e`: FAIL, 1 P1 and 3 P2; native QA after the Draft PR accepted as long
  as it passes before Ready. Taken: (P1) no `svc/outbox.rs` accessor: sequences are bounded in the FFI and an exhausted
  outbox is dropped before anything is published (decision 4); (P2) the QA checklist restores the Go vector state, which
  carries a granted uplink key, before enqueueing; (P2) a failed adoption closes the handle it was given (tested three
  times in a row); (P2) the exhaustion boundary round trip is tested (2^53-2 enqueued, exported and restored; 2^53-1
  refused and the outbox dropped).
- 2026-12-18 Astra 6.3 code review round 1 at `0c5daf38b9`: FAIL, 2 P1, 3 P2, 1 P3. Fixed with a regression test each
  (shown red by mutation above): (P1) one live wrapper per environment, superseded after its change in flight;
  (P1) open wrappers never make a data key, a vanished key fails closed; (P2) identity read after admission and
  normalized to `ERR_OFFLINE_IDENTITY`; (P2) `invalid` checked after the lease; (P2) native registry built lazily;
  (P3) empty downlink payload omitted as Go does.
- 2026-12-18 Astra 6.3 code review round 2 at `e69fc7ab7d`: FAIL, 3 P1 and 1 P2. This was the last round (owner rule: at
  most two); each finding was fixed with a regression test shown red first: (P1) the existing data key is checked
  before the lease, so a vanished key sends nothing; (P1) `send` runs outside the change queue, so a reopen inside it
  cannot deadlock, and the old delivery acks nothing; (P1) the identity is read before the ticket, and ticket, native
  call and settlement share one turn, so a retirement during the read dispatches nothing; (P2) a superseded wrapper's
  `failClosed` revokes through the live one. No third review round was run; the coordinator's QA and CI on the PR
  head remain the gates before Ready.
- 2026-12-18 Astra 6.3 confirm-only round (coordinator request) at `5acce14c4e`: FAIL, 1 P1: the microtask gap between the
  queued lease step and `send` let a revocation land after the last fence check. Fixed in `d5ead2a6c4` (fences rechecked
  right before `send`); the regression revokes at every microtask from 0 to 20 after the lease and requires that no send
  starts after the revocation (red at 4 turns without the fix). Gates rerun green on the fix (vitest 264, typecheck,
  oxlint, ratchets, discipline, `git diff --check`); not reviewed again.
- 2026-12-18 merge of `origin/goat2` at `4120706542` (L2-B #6272, L2-A #6273, L2-C #6271 landed), one merge commit. Conflicts kept
  all four groups: `goat2-client-ffi/src/lib.rs` (http media, pairing, sleep and outbox modules), `Cargo.toml` (one
  `zeroize` entry, its comment names the outbox) and `Cargo.lock` (`aes-gcm`, `base64` and `url`), `SmokeMain.swift` and
  `generate-bindings.sh` (pairing, sleep and outbox smokes). `GoatPenRsModule` merged cleanly with all four group
  definitions. The merged `freezeGuard.test.ts` now checks `StaticFunction`s, so the 17 synchronous `GoatPenRs.Outbox`
  functions are recorded there with why they cannot stall the JS thread (bounded CPU, the measured worst cases above).
  Gates on the merged tree: `cargo test --locked -p goat2-client-ffi` (every suite, including the four group suites) and
  `-p goat2-mobile-transport`, clippy `-D warnings`, fmt, `generate-bindings.sh --check`, vitest (outbox, wrapper,
  freezeGuard, switch, serviceGroups and the rest: 271), typecheck, oxlint, ratchets (`rust-file-lines-over-1000` 132 / 134),
  discipline, `git diff --check`. The full mobile unit project ran 9273 passed and 1 failed:
  `src/connection/roaming.integration.test.ts` "keeps background idle work bounded during repeated path notifications",
  which fails the same way with the `origin/goat2` mobile tree (base failure, not this PR).

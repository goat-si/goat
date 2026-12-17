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

1. **Handle table in Rust.** `pen_outbox_ffi.rs` keeps a process-wide table `handle -> Mutex<OfflineOutbox>`; handles
   are positive integers below 2^53 that are never reused; at most 64 are open (`ERR_OFFLINE_HANDLES_FULL`). Swift and
   Kotlin hold no outbox state: every static function passes strings and JS numbers to one Rust function and maps the
   one Rust error type to a coded JS error. Rust owns validation, encodings and codes, so both platforms behave the same
   and `cargo test` proves it.
2. **Synchronous calls.** Every `GoatPenRs.Outbox` function is a synchronous `StaticFunction`. The JS wrapper takes the
   ticket, calls native and settles in one JS turn, so an activation cannot retire between dispatch and settle (AppState
   events arrive between turns). Cost: work runs on the JS thread; the bounded worst case is a full queue (256 x 64 KiB)
   sealed or restored (one AES-GCM pass over at most ~16 MiB). Typical queues are a few small approvals.
3. **Strings and JS numbers at the boundary.** Binary values cross as unpadded base64url (keys, envelopes, payloads),
   the sealed state as standard padded base64, the data key as 64 lowercase/uppercase hex digits. Every number arrives
   as `f64` and Rust accepts only finite integers within ±(2^53-1) in the expected range (`ERR_OFFLINE_INVALID`).
4. **Create generates the recipient key in Rust.** `create` takes the recipient P-256 scalar only for Go-parity tests;
   an empty value makes Rust draw one from the OS CSPRNG (bounded retries, buffer zeroized), so the scalar never needs
   to pass through JS. JS reads `recipientPublicKey` for pairing; the scalar lives only inside the sealed state.
5. **Error codes** (one Rust enum `PenOutboxError::Failed { code, reason }`; reasons are fixed texts, never secrets):
   the 14 Go codes one to one for `OutboxError`, plus `ERR_OFFLINE_HANDLE` (unknown or closed handle),
   `ERR_OFFLINE_HANDLES_FULL`, `ERR_OFFLINE_ENTROPY` (CSPRNG failure) and `ERR_OFFLINE_INTERNAL` (a Rust panic caught
   at the boundary, or an outbox whose lock a panic poisoned: that handle answers `ERR_OFFLINE_INTERNAL` from then on).
   Bad base64 of a downlink is `ERR_OFFLINE_INVALID` (Go bridge). In `restore`, the identity is validated first
   (`ERR_OFFLINE_INVALID`, never a wipe), then a sealed value that is not base64, a data key that is not 32 bytes of
   hex, a short input or a failed open are `ERR_SEALED_KEY_LOST` (fail closed, the store wipes); a decrypted state
   that does not parse stays `ERR_OFFLINE_INVALID` (core).
6. **JS factory** `apps/mobile/src/state/penOfflineOutbox.ts`: `createPenOfflineOutboxFactory({ identity, native?,
   switch? })` returns `{ create, restore }` (`restore` satisfies `OfflineOutboxFactory`) producing handles that
   implement `OfflineOutboxNative` plus `recipientPublicKey`, `uplinkEpoch`, `openDownlink`, `commitDownlink`,
   `release`, `close`. Every call:
   - takes `beginPenServiceOperation("outbox")` immediately before dispatch. Not `rust`: the ticket is settled, no
     native or Go code runs, and the call rejects with `PenOutboxUnavailableError` (`code: "ERR_OFFLINE_UNAVAILABLE"`,
     `reason` = the ticket reason: `default`, `native-missing`, `latched`, `background`, ...).
   - `rust`: calls `GoatPenRs.Outbox.<fn>` and settles once: `ok` on success; `error` for a coded domain error
     (`ERR_OFFLINE_*` except INTERNAL, and `ERR_SEALED_KEY_LOST`); `fatal` for `ERR_OFFLINE_INTERNAL`, an uncoded
     native error or a missing native class/function (a broken binary): the group latches to `disabled`.
   - `stale` settlement (cannot happen with synchronous native calls; handled anyway): the result is dropped, the native
     handle is closed (its in-memory state may hold the dropped change; the last saved sealed state stays the truth) and
     the wrapper is poisoned (`ERR_OFFLINE_STALE` on every later call); a stale `create`/`restore` closes the new handle.
   - Teardown runs without a ticket: `close()` only drops the Rust handle (the core zeroizes on drop), and `revoke()` on
     a non-Rust ticket closes the handle instead of calling Rust, then rejects. A latched or backgrounded group must
     still be able to drop keys.
   - `closeAll` once per JS runtime (`globalThis` slot), right before the runtime's first Rust `create`/`restore`:
     handles of an earlier JS runtime (reload) can never be reached again and would hold the 64 slots.
   - Native lookup is lazy (`requireOptionalNativeModule("GoatPenRs")?.Outbox`), so importing the module touches no
     native code and the startup module graph does not change.
7. `encrypted-approval-outbox.ts`: `OfflineOutboxNative` gains an optional `close`; `failClosed` calls it after
   `revoke` (inside the existing try) so a revoked outbox frees its slot. No other behavior change.

## Files

- New `crates/goat2-client-ffi/src/pen_outbox_ffi.rs`; `crates/goat2-client-ffi/src/lib.rs`: one line
  (`mod pen_outbox_ffi; pub use ...` kept to one `pub use` line next to it, or a single `pub mod`).
- New `crates/goat2-client-ffi/tests/pen_outbox_ffi.rs`.
- `apps/mobile/modules/goat-pen-rs/ios/GoatPenRs+Outbox.swift`, `android/.../GoatPenRsOutbox.kt`: `rustVersion = 1` and
  the static functions.
- New `apps/mobile/modules/goat-pen-rs/ios/tests/OutboxSmoke.swift`; `ios/tests/SmokeMain.swift` (one call) and
  `scripts/generate-bindings.sh` (compile the smoke file, check the staticlib exports the outbox functions).
- New `apps/mobile/src/state/penOfflineOutbox.ts`, `penOfflineOutbox.test.ts`; `encrypted-approval-outbox.ts` (item 7).
- This devlog.

Not touched: `GoatPenRs+{Pairing,HttpMedia,Sleep}.swift`, `GoatPenRs{Pairing,HttpMedia,Sleep}.kt`, `GoatPenRsModule`,
`penServicesSwitch.ts` (used as is), L1-E files, `goat2-mobile-transport/src/svc/*`.

## Failure-first tests

Written before the code, run red, then green:

- Rust (`tests/pen_outbox_ffi.rs`, real core, Go vectors from `goat2-mobile-transport/tests/fixtures/svc_l2cd/`):
  create with Go's scalar and host key opens the host crate's and Go's downlinks (JSON shape and base64url payload as the
  Go bridge), replay after commit is `ERR_OFFLINE_REPLAY`; restore of Go's sealed state with the hex DEK gives pending 2,
  epoch 2 and Go's tombstone bytes on revoke; wrong DEK, bad hex, bad base64 and truncation are `ERR_SEALED_KEY_LOST`; a
  bad identity is `ERR_OFFLINE_INVALID` before the sealed bytes are looked at; enqueue -> lease JSON -> ack -> export ->
  restore round trip; the uplink envelope's signer is the identity's Ed25519 key (`from_phone_noise_key` when no sign
  key) and its signature verifies; an empty recipient key generates a valid key (65-byte public key, two creates differ);
  every number check (NaN, Inf, fractions, > 2^53-1, negatives where refused); unknown and closed handles, never reused
  ids, the 64-handle cap, `close_all`; revoked handle keeps `pending_count` 0 / recipient key "" / tombstone and refuses
  the rest with `ERR_OFFLINE_REVOKED`; each `OutboxError` maps to its Go code.
- Swift 6 smoke (`OutboxSmoke.swift`, generated bindings + real dylib): the Go vector round trip above through the
  Swift API, the error enum carries the code.
- vitest (`penOfflineOutbox.test.ts`, a fake `GoatPenRs.Outbox` with the Rust handle semantics, the real switch over an
  in-memory KV):
  - default record: every call rejects `ERR_OFFLINE_UNAVAILABLE` (`default`), the fake native and the Go module loader
    are never called, counters show no eligible demand.
  - configured `rust`, version 1, foreground: `adoptEncryptedApprovalOutbox` + `answer` + `deliver` +
    `openEncryptedApprovalOutbox` (restore) + `failClosed` run end to end on `GoatPenRs.Outbox` only (no Go loader call),
    the pending marker is written and cleared by the health window, counters `actual == success`.
  - configured `rust`, `version()` 0 or missing (OTA on an old binary): `native-missing`, no outbox function called.
  - N1: background retires the activation (next call `background`, no native call); foreground starts a new activation
    and the same handle works; a call during which the activation retires settles `stale`, closes the handle and
    poisons the wrapper; `ERR_OFFLINE_INTERNAL` and an uncoded throw settle `fatal` and latch the group (persisted);
    a coded domain error is `error` (`already-answered` result, no latch); revoke on a latched group closes the handle.
  - `closeAll` runs once per runtime before the first create.

## Verification floor

`cargo test --locked -p goat2-client-ffi`; `cargo clippy -p goat2-client-ffi -p goat2-mobile-transport --all-targets
--locked -- -D warnings`; `cargo fmt --all -- --check`; `apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh
--check` (determinism, `check-apple-deps` x3, Swift 6 smoke); vitest (`penOfflineOutbox.test.ts`,
`encrypted-approval-outbox.test.ts`, `penServicesSwitch.test.ts`, `serviceGroups.test.ts`, `startupModuleGraph.test.ts`);
`pnpm --filter @goat/mobile typecheck`; `pnpm lint:oxlint`; `pnpm check:ratchets`; `node scripts/check-discipline.ts
origin/goat2 HEAD`; `git diff --check`. Astra 6.3 (high, default tier) plan and code review, 0 P0 / 0 P1.

NOT RUN (planned): Android Gradle compile/unit tests and the iOS simulator (coordinator QA after the Draft PR).

## Open gaps

- No app flow opens an outbox yet (P9-2 built the store and wrapper without a caller); pairing must still send
  `recipientPublicKey` to the host and route downlinks to `openDownlink`/`commitDownlink`. A later lane wires it.

## Review log


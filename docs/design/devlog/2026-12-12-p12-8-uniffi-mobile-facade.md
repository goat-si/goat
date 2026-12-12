# P12-8: UniFFI mobile facade over goat2-client-core

Lane: PRD Part 12, P12-8 (independent PABCD lane on mac-studio). Base: `origin/goat2` @ `deb64069d4` (P12-6 #5467 merged).
Branch: `feat/p12-8-uniffi-mobile-facade`. Class: C3 (new FFI boundary: locking, callbacks, panics).

## Problem

`crates/goat2-client-core` (P12-6) is plain data and pure functions with no lock and no binding. The native mobile
feed (P12-9) must call it from Swift and Kotlin directly, so `text_append` deltas never cross into JavaScript. When native
code takes those frames, the JS wire never sees them: `packages/client-runtime/src/goat2/wire.ts` `watchdog.touch()`
(silence timeout 90 s) and `apps/mobile/src/connection/penSocket.ts` `touchGovernorLease()` would read a busy socket as
silent and close it.

## Plan

1. `crates/goat2-client-ffi` (layer 1, on goat2-client-core): `uniffi = "0.33.0"` proc-macros, no UDL.
   crate-type `lib` + `staticlib` (iOS) + `cdylib` (Android, host-side bindgen). One library for every mobile
   Rust surface ("megazord"): later surfaces (the P9 transport bridge) join this crate, never a second staticlib.
2. Types: `#[uniffi::remote(Record|Enum)]` over the core's own types (`ThreadKey`, `StreamScope`, `ItemKey`,
   `StreamLane`, `StreamKind`, `ThreadCursor`, `TextAppendInput`, `LogEvent`, `Change`, `ChangeBatch`,
   `AppendOutcome`, `CursorOutcome`, `TextSnapshot`, `ToolOutputSnapshot`), so a field change in the core fails the
   FFI build instead of drifting. New FFI-only records: `IngestFrame`, `IngestReport`, `EngineConfig`,
   `ChangeSignal`, `TransportActivity`, `ScopeWindow`.
3. `ClientCoreEngine` object: `Mutex<ClientCore>`; `open_scope`, `remove_scope`, `retain_account_generation`,
   `scopes`, `observe_cursor`, `apply_text_append`, `ingest_batch(scope, frames)` (one lock for the batch, capped at
   `max_ingest_frames`), `drain_changes(byte_budget)` (budget clamped to `[CHANGE_OVERHEAD_BYTES, max_drain_bytes]`),
   `snapshot_window(scope, request)` (paged, byte-bounded), `subscribe(listener) -> id`, `unsubscribe(id)`,
   `record_transport_activity(frames, bytes)`, `take_transport_activity()`.
4. Listener (`#[uniffi::export(with_foreign)] trait ChangeListener`): `on_changes_available(ChangeSignal)` is a wake
   signal (pull model: the listener calls `drain_changes`); one wake per drain cycle (armed by each drain).
   `on_transport_activity(TransportActivity)`: leading-edge coalesced, at most once per `activity_interval_ms`
   (default 1 s, max 15 s, far below the 60/90 s silence timeouts); `take_transport_activity` polls the remainder.
5. Locking contract: no Rust lock is held while a foreign callback runs (listeners are cloned out of their lock, the
   core lock is dropped first); callbacks may re-enter any engine method. A panicking listener is caught and skipped;
   a poisoned core lock returns `ClientCoreError::Poisoned` (the caller rebuilds the engine and resyncs) instead of
   reading half-applied state. Bounded: frames per ingest, drain bytes, snapshot bytes, listeners.
6. Snapshot contract: `snapshot_window` returns `revision`; changes queued before it can still be drained afterwards,
   so consumers apply `TextAppended` by offset (skip UTF-16 units already held), as `appendStream` does. A test replays
   the drained tail over a mid-stream snapshot and checks it converges to the final core state.
7. `apps/mobile/modules/goat-pen-rs`: `scripts/generate-bindings.sh` (build cdylib, `uniffi-bindgen generate
   --library` for swift and kotlin, deterministic output), Swift and Kotlin bridge entrypoints (pure bridge classes plus
   thin Expo module classes), a Swift 6 smoke test compiled and run against the generated bindings, README. No
   `expo-module.config.json` yet, so Expo autolinking and the app builds are unchanged until P12-9 wires it.
8. Root `Cargo.toml`: workspace dep `uniffi = 0.33.0` (default features off) and `[profile.release-mobile]`
   (inherits release, `opt-level = "s"`, thin LTO, `codegen-units = 1`, `panic = "unwind"` kept for UniFFI's
   panic catching). `docs/structure/40_deps.md`: the new dependency.

## Verification plan

`cargo fmt --all --check`, `cargo test -p goat2-client-ffi` (contract tests plus an in-process Swift and Kotlin bindgen
test over the built cdylib), `cargo clippy -p goat2-client-ffi --all-targets --no-deps -- -D warnings`,
`scripts/generate-bindings.sh --check` (Swift 6 smoke compile and run), `python3 scripts/check-layers.py --manifests`,
`pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`.

## Audit (A gate)

Grok 4.7 (review task, GO-with-fixes) and the Opus 5.5 advisor (`aside exec`). Folded in:

- `uniffi` default features off keeps `macro-scaffolding` explicitly (workspace dep); `uniffi =0.33.0` pinned. The
  generator bin's `bindgen-cli` feature also needs `uniffi/cargo-metadata`, or bindgen ignores `uniffi.toml` (found by
  generating: default names and package `uniffi.goat_client_core`).
- `#[uniffi::export(foreign)]` (`with_foreign` is a deprecated alias for `rust, foreign` in 0.33; no Rust listener
  crosses to Swift/Kotlin, so `foreign` suffices). Listener methods return
  `Result<(), ListenerError>` with `From<UnexpectedUniFFICallbackError>`: a Swift/Kotlin throw becomes `Err`, not a Rust
  panic. Swift listener methods are `throws`.
- The last drop of a foreign listener runs Swift/Kotlin code: `unsubscribe` and the dispatch copy drop it after every
  lock is released (RED: dropping under the guard deadlocks `the_last_listener_reference_drops_outside_every_lock`).
- Lost wake (Grok P1-2, the one real case): a listener that throws before draining left the wake disarmed, so later
  changes woke nobody. A wake that reached no listener or that any listener failed now re-arms (RED -> GREEN:
  `a_wake_that_failed_is_sent_again_on_the_next_change`). The other races Grok listed do not apply: arming (in
  `drain_changes`) and the wake decision (after each mutation) both happen under the core lock; `subscribe` with pending
  changes wakes the new listener at once.
- Plain-data locks (listener map, heartbeat counters) recover from poisoning; the core lock returns `Poisoned`.
- Kotlin: `android = true`, `java_8_compatible = true` (minSdk 24, `reachabilityFence` needs 28), JNA `@aar`, R8 keep
  rules.
- Snapshot convergence (Grok P1-1) was audited against an append-only overlay; the built rule applies every queued
  change in order (barriers, replaces with their base, base moves on appends) and skips only appended units already
  held or appends past the held end / to items not held. Evidence: `a_window_plus_later_changes_rebuilds_the_engine_at_every_step`
  takes a window at every step of a stream with coalesced and split text, the 64 Ki command tail cut, a 66-output prune,
  resyncs, completion, finishes, run change and an epoch reset, in pages of 1 B, 300 B and 1 MiB, and compares the
  mirror with the engine after every later step. RED: ignoring `ItemCleared`, ignoring base moves, or appending
  without the offset rule each fail it (the last at a window taken mid-coalesce, which proves pre-window changes do
  come out again).

Known gap (core-owned, not this lane's paths): `TextSnapshot` has no `base`, so a live text that a `replace` frame
restarted at a nonzero offset cannot be resumed exactly from a window (tool outputs carry `base`). Adding `base` to the
core record breaks this crate's build at `src/types.rs` on purpose; follow-up for the client-core owner.

## Verification (first build, 04a88a600e, mac-studio)

- `cargo fmt --all --check`: clean.
- `cargo test -p goat2-client-ffi`: 14 passed (10 contract, 3 snapshot/concurrency, 1 bindgen: Swift + Kotlin generated
  in process from the built cdylib, byte-identical twice, expected names and signatures present).
- `cargo clippy -p goat2-client-ffi --all-targets --no-deps -- -D warnings`: clean, with and without `--features bindgen-cli`.
- `scripts/generate-bindings.sh --check`: deterministic; the debug staticlib exports 64 engine methods; Swift 6
  (`-swift-version 6`, Swift 6.4) compiles the generated bindings, `GoatClientCoreBridge.swift` and
  `ios/tests/SmokeMain.swift` with no warnings, and the smoke run passes (Korean/emoji UTF-16 offsets, wake -> drain on
  the bridge queue, thrown `ClientCoreError`, ingest from a detached Task, window, close).
- `python3 scripts/check-layers.py --manifests`: ok, 58 crates, 0 violations (the brief's `scripts/check-layers.ts` does
  not exist; the Python checker is the one `pnpm check:ratchets` runs).
- Size (host arm64 cdylib, `release-mobile`): 601 KiB with `opt-level = "s"`; 538 KiB with `"z"`; fat LTO gave no gain.
  Kept `"s"`.

NOT RUN: iOS/Android target builds (`aarch64-apple-ios`, `aarch64-linux-android` are not installed on mac-studio;
installing toolchain targets is owner-only). NOT RUN: Kotlin compile of the bindings and `GoatClientCoreBridge.kt` /
`GoatPenRsModule.kt` (no kotlinc or JDK here); the Kotlin bindings are generated and checked for their signatures.
NOT RUN: Expo glue `GoatPenRsModule.swift` compile (needs ExpoModulesCore; the module is not autolinked until P12-9).

## Post-build review (C gate)

Grok 4.7 (continued A-gate reviewer, FIX-FIRST) and the Opus 5.5 advisor (`aside exec`, final diff). Both found the
same P1; the advisor found two more. All fixed:

- Paging by position lost items (both). `snapshot_window` rebuilt the entry list per page and skipped `start`
  entries, so an item cleared between pages shifted the next item off every page; the apply rule then skipped that
  item's appends for good. Grok's frames (items a, b, c; page 1 holds a; a completes and b grows; page 2 skips b) are now
  `an_item_removed_between_pages_does_not_hide_the_next_one` (RED before the fix: the mirror held only c). Fix: entries
  in `(source_thread, lane, item_id)` order, pages continue after a `WindowCursor` key, so each page is a consistent view
  of its own keys and the per-item replay argument holds across pages taken at different revisions. The step matrix now
  ingests the next script step between every two pages.
- Several drainers split one queue (advisor). Every listener was woken and could drain, so two consumers would each
  get an arbitrary share of the changes (and the Expo module's bridge drained and dropped batches). Now one
  `ChangeListener` per engine (`subscribe`, a second is refused with `ChangeListenerTaken`) and many `ActivityListener`s
  for the heartbeat (`subscribe_activity`). The Expo modules take only the heartbeat until P12-9's feed drains.
- Wake gaps (advisor): a failed subscribe-time wake re-arms; removing the change listener re-arms (RED -> GREEN: the
  late-listener assertion in `listeners_wake_once_per_drain_cycle` gets 1 wake instead of 2 without it); a poisoned
  core read inside `subscribe` removes the listener before returning; closed bridges throw (Swift
  `ListenerError.Failed`, Kotlin `ListenerException.Failed`, also on a rejected executor) so the engine counts the wake as
  undelivered and re-arms it.
- P2s taken: both bridges hop the heartbeat to their own queue/thread; Swift `start()` serializes with `close()` (a
  lifecycle lock held across `subscribe`, whose synchronous wake takes only the state lock); Kotlin `close()` awaits the
  worker before the module closes the engine; Swift module events and stats are `Double` like Kotlin, through a
  Sendable event sink; the bindgen test asserts no `Reference.reachabilityFence(` in the Kotlin output;
  `generate-bindings.sh --out` only accepts its own folder or a scratch folder (it empties the folder);
  `release-mobile` keeps the symbol table (`strip = "none"`) so the platform build strips and Android keeps an
  unstripped copy for crash symbolication. Noted for P12-9: 16 KB page alignment of the Android `.so`.

Final verification after the C-gate fixes is recorded below.

## Verification (after the C-gate fixes, mac-studio)

- `cargo fmt --all --check`: clean. `cargo clippy -p goat2-client-ffi --all-targets --no-deps -- -D warnings`: clean, with and
  without `--features bindgen-cli`.
- `cargo test -p goat2-client-ffi`: 15 passed (10 contract, 4 snapshot/concurrency incl. the between-pages sequence, 1
  bindgen). `cargo test -p goat2-pen-rs`: 4 passed (unchanged crate).
- `scripts/generate-bindings.sh --check`: deterministic; the debug staticlib exports 68 engine methods; the Swift 6 smoke
  test (now also: a second change listener refused with `ChangeListenerTaken`, a heartbeat-only bridge, a closed bridge
  throwing) compiles with no warnings and passes. `--out /tmp/x` and `--out .` are refused.
- `python3 scripts/check-layers.py --manifests`: ok, 58 crates, 0 violations. `pnpm check:ratchets` and
  `node scripts/check-discipline.ts origin/goat2 HEAD`: see the PR (run on the pushed head).
- `Cargo.lock`: additions only (no existing package changed version; existing references to `uniffi`, `askama_*`,
  `cargo-platform` gained version qualifiers because two versions are now in the lock).
- Size (host arm64 cdylib, `release-mobile` with the symbol table kept): 886 KiB; 618 KiB after `strip -x`.

NOT RUN: iOS/Android target builds (targets not installed; owner-only). NOT RUN: Kotlin compile (no kotlinc/JDK on
mac-studio). NOT RUN: Expo glue compile (`GoatPenRsModule.swift` needs ExpoModulesCore; not autolinked until P12-9).

## C gate round 2

Grok 4.7 confirmed the key-cursor paging (a same-id recreate or a `SourceReset` between pages converges through the
queued barrier and replace) and the engine's wake rules. One P1, fixed: Swift `close()` did not take the lifecycle lock,
so a `close()` racing `start()` could miss the ids `start()` was about to publish and leave a closed bridge installed as
the change listener for good (every wake throws and re-arms, a replacement gets `ChangeListenerTaken`). `close()` now
takes the lock; `start()`'s failure path calls the unlocked `shutdown()`. RED -> GREEN: the smoke test races
`start()` against `close()` 500 times; without the lock it failed within 1-10 rounds on each of three runs, with it all
500 pass. P2 taken: Kotlin `close()` skips waiting for the worker when called from the worker (`onBatch`/`onError`).
Kotlin `start()`/`close()` already share one monitor. Review rounds are used up (two); later findings fix forward.

## Sync with P12-9a (#5495)

`goat2-client-core` `TextSnapshot` gained `base_utf16`. As designed, the remote mirror in `src/types.rs` stopped compiling
until the field was added; `snapshot_window` text entries now carry it, which closes the "Known gap" above. The test
mirror takes live text's base from the window and compares it. Note: a `replace` frame for live text restarts it at
stream offset 0 whatever the frame's offset (`apply_streaming`, threadSync parity), so live text's base is 0 today; the
new test `a_window_carries_the_base_of_live_text` appends at `base_utf16 + length` after a window of a replaced item.
Verified on the merge with goat2: `cargo test --locked -p goat2-client-ffi` 16 passed, `generate-bindings.sh --check`,
check-layers, `pnpm check:ratchets`, check-discipline (see the PR for the head SHA).

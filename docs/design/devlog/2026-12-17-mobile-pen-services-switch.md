# Mobile Pen services switch and GoatPenRs group pattern (Phase 2 L2-S)

## Goal

Phase 2 moves four Go Pen service groups on the phone to Rust in four parallel wire lanes
(L2-A-wire pairing, L2-B-wire HTTP/media, L2-C-wire sleep, L2-D-wire outbox). This slice gives them:

1. `apps/mobile/src/lib/penServicesSwitch.ts` (`goat.mobile.pen_services.v1`): one independent switch per group with a
   crash latch, activation IDs, foreground-only activation, retirement of stale results (N1) and counters for the Phase 2
   exit gate. Every group starts on its fallback (`go`; `outbox` is `disabled`), so runtime behavior does not change.
2. A registration pattern in `apps/mobile/modules/goat-pen-rs` where each group owns one Swift and one Kotlin file and
   the module already registers all four, so the wire lanes edit only their own files.

Classification: C4 (persisted switch state, a new native module surface, mobile rollback invariants).

## Baseline and audit evidence

Baseline `origin/goat2` at `a14708785d` (2026-12-17, after #6227 and #6231).

- `apps/mobile/src/connection/penTransportSwitch.ts` is the model: per-launch decision, pending marker before first
  Rust use, 10 s health window, 2 unconfirmed activations latch rollback, damaged state left untouched and Go used.
  This slice does not change it.
- Expo modules core 58.0.22 (patched). Swift `ModuleDefinitionBuilder.buildBlock(_: AnyDefinition...)` has no
  `buildArray`/`buildExpression`, and `ModuleDefinition(definitions:)` is internal, so a helper cannot add several
  functions to the module block, and a nested `ModuleDefinition` is classified `.unknown` and dropped
  (`ios/Core/Objects/ObjectDefinition.swift:55`). `Class(name) { StaticFunction... }` is one definition that carries any
  number of functions, on both platforms (`ClassFactories.swift:26`, `ModuleDefinitionBuilder.kt:169`).
- Kotlin `Events(...)` replaces the previous declaration (`ObjectDefinitionBuilder.kt:439`); Swift appends. A group
  that called `Events` on Android would silently drop the module's core events.
- `expo-updates` ships JS over existing native builds (`app.config.ts` runtimeVersion policy), so JS cannot assume a
  group's native Rust path exists.
- A probe repo showed that two branches each inserting one line at the same anchor conflict in git. Four wire lanes
  adding a registration line each to `GoatPenRsModule` would conflict.
- `GoatPenRs.podspec` compiles `ios/*.swift`; Gradle compiles `android/src/main/java/**`. New files need no build edit.

## Decisions

1. Each group is one Expo class on `GoatPenRs`: `GoatPenRs.Pairing`, `GoatPenRs.HttpMedia`, `GoatPenRs.Sleep`,
   `GoatPenRs.Outbox`, with static functions. Swift `ios/GoatPenRs+<Group>.swift` holds
   `extension GoatPenRsModule { func <group>Definition() -> ClassDefinition }`; Kotlin
   `android/.../GoatPenRs<Group>.kt` holds `internal fun GoatPenRsModule.<group>Definition(builder: ModuleDefinitionBuilder)`.
   Both are module extensions, so group code reaches the module's internal state the same way on both platforms.
2. All four classes are registered now (one line each in `GoatPenRsModule`), each with `static version()` returning its
   native Rust version, 0 in this slice. A wire lane raises its version to 1 in its own file when its functions land.
3. `GoatPenRsServiceGroups` (Swift and Kotlin) lists the groups (id, JS name, version, events) and builds the module's
   single `Events` declaration as core events plus every group's events, refusing duplicates at module load.
4. JS reads `GoatPenRs.<JsName>.version()` only for groups configured `rust`; a missing module, class or function, a
   throw, or a version below `PEN_SERVICE_RUST_VERSION` (1) keeps that group on its fallback for the launch.
5. Lifecycle comes from React Native `AppState` through an injected subscription installed by `App.tsx` right after
   `penTransportLaunch()`; `platform.ts` (L1-E) is not edited. Intentional JS reloads (`app-updates.ts`) retire first.
6. Group code needs no module state in this slice. When a wire lane needs some (events, the transport bridge), it adds
   a narrow `internal` helper on `GoatPenRsModule` instead of widening `private` state.

## Contracts

### Persisted record (`goat.mobile.pen_services.v1`, hot-shell KV)

```ts
{ v: 1, groups: { [group: string]: { configured: "rust" | "fallback", pending: boolean, crashes: number,
                                     latchedAtMs: number | null, activation: number } } }
```

- One writer: the JS runtime that owns the launch (`globalThis` slot, as in the transport switch). Every mutation is a
  synchronous read-modify-write of the latest stored record that changes only its own group entry and keeps every
  other group and top-level field (semantic JSON round-trip, not byte-for-byte).
- Every successful write also carries every other group's owed write (a latch above all, or a marker clear guarded by
  its activation) and settles it, so a latch that storage once refused can never stay only in memory past a later
  successful write of any group.
- Absent key or absent group entry: defaults `{ configured: "fallback", pending: false, crashes: 0, latchedAtMs: null,
  activation: 0 }`. Nothing is written until a group is configured or activated.
- Top level unparseable, not a plain object, `v !== 1` or `groups` not a plain object: every group uses its fallback
  (reason `damaged`) and launch, activation, lifecycle and latch code never write the key.
- A group entry is valid only as a plain object with `configured` in the set, boolean `pending`, safe non-negative
  integer `crashes` and `activation`, and `latchedAtMs` null or a finite number. A malformed entry keeps that group on
  its fallback (`damaged`), is never rewritten by runtime code and is kept in writes of other groups.
- Group names come from the fixed list; lookups use own properties only, so `__proto__`, `constructor` and other
  inherited names are unknown groups. Entries of unknown groups (a newer build) are kept and ignored.

### Launch (once per JS runtime, `penServicesLaunch(deps?)`)

Per group, in order: non-durable storage -> fallback (`non-durable`); damaged -> fallback; `latchedAtMs !== null` ->
fallback (`latched`); `pending` from an earlier runtime -> `crashes + 1`; at `PEN_SERVICES_CRASH_LIMIT` (2) persist the
latch (`latchedAtMs = now`, pending false) and fall back (`latched`), otherwise persist `{ pending: false, crashes }`
(write failure -> fallback `storage`); `configured !== "rust"` -> fallback (`default`); native version not a safe
integer >= 1 -> fallback (`native-missing`); else `rust` (`configured`). The launch also records whether the group
was configured `rust` for the counters. The latch has no clear path in this slice.

### Operations and N1

- `beginPenServiceOperation(group)` returns an opaque frozen ticket `{ id, group, backend, activationId, reason }`,
  tracked by identity. A wire lane takes it immediately before dispatching to its backend. An unknown group returns
  `disabled` (`unknown-group`) and touches no state.
- Activation (foreground only): when the launch backend is `rust`, the group is not latched, no reload is in
  progress and no activation is current, a foreground call persists `{ pending: true, activation: id }` with
  `id = max(stored.activation, lastIssued) + 1`, refused past `Number.MAX_SAFE_INTEGER` (`exhausted`), and arms the
  10 s health window. Background (`background`), a failed write (`storage`) or a reload in progress (`reloading`)
  returns the fallback and leaves the group idle. Tickets of the current activation are Rust.
- `settlePenServiceOperation(ticket, "ok" | "error" | "fatal")` consumes the ticket once: `processed` for a ticket of
  the current activation (or a fallback ticket), `stale` for a Rust ticket whose activation was retired (counted as
  stale only; a stale `fatal` latches nothing), `duplicate` for a ticket already settled or not issued by this
  runtime. `fatal` (a Rust fault that must not repeat) on a current ticket latches the group: the activation retires,
  the latch is enforced in memory at once and persisted, and a failed write is retried before any other write of that
  group on every later lifecycle event and begin.
- Health: the timer is bound to its runtime and activation ID. When it fires for the current activation it persists
  `{ pending: false, crashes: 0 }` only if the stored entry still has that activation; one retry after 1 s, then on
  the next lifecycle event.
- Retirement: backgrounding retires every current activation (IDs never reused), cancels its timer and clears its
  pending marker with the crash count kept (OS suspension is not a crash; a failed clear retries on the next
  lifecycle event, guarded by activation ID). `retirePenServicesForReload()`, called by `app-updates.ts` right
  before `Updates.reloadAsync()`, does the same, refuses new activations and returns `restore()`, which the caller runs
  if the reload rejects.
- `setPenServiceConfigured(group, "rust" | "fallback")` persists the preference for the next launch, keeping the rest
  of the entry and record. It first flushes every owed write, and puts the group's own still-owed latch or marker
  clear in the same write. It replaces an unparseable record, a non-object or a malformed entry; it refuses (false,
  nothing written) when the store cannot be read or the record is an object whose `v` is not 1.
- A store that cannot be read at launch keeps every group on its fallback (`storage`); it is never treated as damaged
  data that may be replaced.

### Counters (per launch, per group, `penServicesCounters()`, `subscribePenServicesCounters()`)

`eligible` (begins while the group's launch record is configured `rust`, whatever its effective backend, so a
rolled-back or native-missing group still shows its demand), `actual` (Rust tickets issued), `fallback` (eligible
begins served by the fallback) with `fallbackBy` per reason (`latched`, `native-missing`, `non-durable`, `storage`,
`background`, `reloading`, `exhausted`), `success` / `failure` / `fatal` (processed Rust settles), `stale`, and
`storageFailures` (durable writes refused). Invariants: `eligible = actual + fallback`,
`actual >= success + failure + fatal + stale`. Subscribers are called after each public call has finished changing
state, so a subscriber that calls back in never sees or creates a half-made ticket. A throwing subscriber goes to
`reportError` (default: rethrown on a timer) and the others still run. The crash count saturates at
`Number.MAX_SAFE_INTEGER`.

## Files

- New: `apps/mobile/src/lib/penServicesSwitch.ts`, `apps/mobile/src/lib/penServicesSwitch.test.ts`.
- New: `apps/mobile/modules/goat-pen-rs/ios/GoatPenRsServiceGroups.swift`, `ios/GoatPenRs+{Pairing,HttpMedia,Sleep,Outbox}.swift`.
- New: `apps/mobile/modules/goat-pen-rs/android/src/main/java/expo/modules/goatpenrs/GoatPenRsServiceGroups.kt`,
  `GoatPenRs{Pairing,HttpMedia,Sleep,Outbox}.kt`, test `android/src/test/java/expo/modules/goatpenrs/GoatPenRsServiceGroupsTest.kt`.
- New: `apps/mobile/modules/goat-pen-rs/serviceGroups.test.ts` (the JS group list, the Swift and the Kotlin registries
  name the same groups, JS names and file names).
- Edited: `GoatPenRsModule.swift` / `.kt` (single `Events` from the registry, four registration lines),
  `apps/mobile/src/App.tsx` (launch call),
  `apps/mobile/src/features/updates/app-updates.ts` (retire before reload), `apps/mobile/modules/goat-pen-rs/README.md` (convention for wire lanes).

## Verification

Failure-first: the switch tests are written before the module and run red. Then:
`pnpm --filter @goat/mobile typecheck`, vitest (`penServicesSwitch.test.ts`, `serviceGroups.test.ts`,
`penTransportSwitch.test.ts`, `penSocket.transportSwitch.test.ts`, `platform.test.ts`), `pnpm lint:oxlint`,
`pnpm check:ratchets`, `node scripts/check-discipline.ts`, `git diff --check`; on lidge after an Android prebuild and
an arm64 Rust build, `./gradlew :goat-pen-rs:compileDebugKotlin :goat-pen-rs:testDebugUnitTest`.

NOT RUN (planned): Swift compile and the iOS simulator (no Xcode on lidge; coordinator Mac QA queue).

## Review log

- 2026-12-17 Astra 6.3 (high/default) plan review round 1: FAIL with 3 P1. Fixed in the contracts above: (1) group-level
  latch replaced by `fatal` settlement of a current ticket, identity-tracked tickets, timers and retries bound to
  runtime and activation; (2) every mutation re-reads the latest record and touches only its own entry, failed latch
  enforced in memory with a prioritized retry and a `storageFailures` counter; (3) `retirePenServicesForReload()` wired
  into both reload paths of `apps/mobile/src/features/updates/app-updates.ts`. P2 fixed: counters keep configured
  demand and partition fallback by reason; validation rejects unsafe integers, arrays, inherited names and exhausted
  IDs; group descriptors live in each group's own file. P2 not done here: a linked Hermes smoke test calling the four
  `version()` functions needs a device or emulator build (NOT RUN, coordinator QA).
- 2026-12-17 Astra 6.3 plan review round 2: FAIL with 1 P1 (a reload could discard an owed marker clear or latch).
  Fixed: `retirePenServicesForReload()` reports `durable`; `app-updates.ts` `flushBeforeReload` fails the flush step when
  it is false, restores, and takes the existing flush-failed and deferred-retry paths without reloading.
- 2026-12-17 Astra 6.3 code review round 1 at `fd7d851d09`: FAIL with 2 P1. (1) A transient read failure let the setter
  replace every group, and two failures could replace a v2 record: reads now tell an I/O failure (fail closed) from
  unparseable, foreign and damaged data. (2) The setter skipped an owed fatal latch, so a later cold launch chose Rust:
  the setter now flushes owed writes and merges the group's owed latch or clear into its own write. P2 fixed: deferred
  subscriber notifications (a re-entrant fatal settle could leave a Rust ticket without an activation), a passed health
  window survives a retried clear at retirement, the crash count saturates, and tests cover non-durable counters. Each
  P1/P2 has a regression test that fails at `da59692e95` (7 of 64) and passes after the fix.
- 2026-12-17 Astra 6.3 code review round 2 at `3a36f689ff`: FAIL with 1 P1 (a preference write for another group, or any
  other group's successful write, left an owed fatal latch only in memory). Fixed centrally in `writeEntry`: each
  successful write carries and settles every other group's owed latch or clear. Regression tests (setter for another
  group, another group's activation) fail at `3a36f689ff` and pass after.
- 2026-12-17 Astra 6.3 code review round 3 at `ba367af3ec`: PASS (0 P0 / 0 P1). P2 fixed forward: reload retirement now
  derives `durable` from the writes still owed after every group retired, since a later group's write can carry an
  earlier group's failed one (regression test fails at `ba367af3ec`).

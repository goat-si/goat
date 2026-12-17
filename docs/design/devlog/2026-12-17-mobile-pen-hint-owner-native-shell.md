# Mobile Pen: Rust-owned direct-hint store and a Go-free native shell (Phase 1 L1-A, L1-B1, L1-B2)

## Goal

The Rust Pen transport on the phone stops depending on the Go module. After this change:

- One owner per launch writes the phone's direct-hint file (`goat-pen-direct-addrs.json`). When the Rust
  library is linked and the machine-socket rollback latch is not set, that owner is a Rust store in
  `goat2-client-ffi`; Go's pairing, HTTP and media dials delegate to it through one gomobile interface and never
  open the file. Otherwise Go owns the file as it does today.
- A sign-out or unpair forget with a cutoff works before any Rust machine socket exists.
- `NativeFrameIngress`, `InboundBatcher` and the Android `NativeSuspension` / `BackgroundQuiesce` classes live in
  `goat-native-controls`, which has no Go dependency; `goat-pen` imports them with unchanged behavior.
- `goat-pen-rs` no longer depends on the `GoatPenNative` pod or the `:goat-mobile-pen-native` Gradle project, so it
  builds and links without `goat-pen`.

Users see no change. Classification: C4 (persisted state ownership, FFI/UniFFI and gomobile contracts).

## Baseline & Audit Evidence

Baseline `origin/goat2` at `e75a058c83` (2026-12-17). Read from code at that commit:

- Go owns the cache today. `pen/mobile/direct_addrs.go` (`DirectAddrCache`: 7-day TTL, 32 nodes, file v1 JSON,
  0600 atomic write, background load with touched/cleared fence) and `pen/mobile/direct_addrs_share.go`
  (`DialToken`, `SharedHints`, `ObserveShared`, `CompleteShared`, `ForgetStoredBefore`).
- The Rust transport reaches it through a UniFFI foreign trait: `crates/goat2-client-ffi/src/pen_direct_hints_ffi.rs`
  (`PenDirectHintStore`), implemented by `apps/mobile/modules/goat-pen-rs/ios/GoatPenDirectHintStore.swift` and
  `android/.../GoatPenDirectHintStore.kt` over `goat-pen`'s `GoatPenDirectHints` and `penbridge.Rust*`
  (`apps/mobile/modules/goat-pen/go/direct_share.go`). Introduced by #6091.
- `goat-pen-rs` depends on Go-module classes: `GoatPenRs.podspec:40-41` (`GoatPenNative`), `android/build.gradle:21-23`
  (`:goat-mobile-pen-native`), `#if canImport(GoatPenNative)` in `GoatPenRsModule.swift`, `GoatClientCoreSockets.swift`,
  `GoatPenTransportBridge.swift`, `GoatPenDirectHintStore.swift`; Kotlin imports `expo.modules.goatpen.NativeFrameIngress`,
  `SuspensionParticipant`, `NativeSuspension`, `GoatPenDirectHints`; smoke source lists in
  `scripts/build-goat-pen-rs.sh:386` and `scripts/generate-bindings.sh:108` name `../goat-pen/ios/NativeFrameIngress.swift`.
- The machine-socket rollback latch exists only in JS: `apps/mobile/src/connection/penTransportSwitch.ts`
  (`goat.mobile.pen_transport.v1` in the hot-shell SQLite store), first evaluated at `apps/mobile/src/App.tsx:111`.
  Native code cannot read it before JS runs, so the per-launch owner must be claimed from JS.
- Android lifecycle: `GoatPenModule.kt:116-125` (observer driving `NativeSuspension`), `:259-264` (added in OnCreate),
  `:925-927` (removed in OnDestroy). iOS `NativeSuspension` already lives in `goat-native-controls`.
- Daemons advertise only `ws` direct candidates (no `wss://` in `pen/internal/daemon/addrs.go` or `direct.go`), so
  the `SharedHints` handoff (bare `ip:port` of `ws://` entries, conformance vector 06) loses nothing in practice.

## Decisions

1. **Owner per launch, claimed from JS, resolved lazily in Go (first wins).** A Go-free registry in
   `goat-native-controls` (`PenDirectHintOwnership`) holds `undecided | go | rust(provider)`. JS, right after
   `penTransportLaunch()` in `App.tsx`, calls `GoatPenRs.claimDirectHints()` when the Rust module is linked and the
   launch is not rolled back (`rolledBack === false`; a non-durable store with no latch still claims Rust). The claim
   opens the Rust store only if the registry is still undecided. Go asks the registry on its first hint use (not in
   OnCreate): rust means Go installs the delegate and never opens the file; undecided becomes go and Go opens the file
   as today. If Go got there first, the Rust claim returns false and the Rust transport runs with its in-memory cache
   for that launch. Either way exactly one writer per launch. Rationale: the latch is JS-only, and module creation
   order is not defined.
2. **Rust store is a port of Go's semantics, in-process.** New `crates/goat2-mobile-transport/src/pen/direct_hints.rs`
   (pure logic plus std::fs, injectable clock, no tokio) and a UniFFI object in `goat2-client-ffi`. The Rust transport
   uses it directly (no foreign callbacks); the old `PenDirectHintStore` foreign trait and
   `new_with_direct_hint_store` are removed.
3. **Go delegates with the existing shared protocol.** Go's dials use `DialToken -> SharedHints -> (dial) ->
   ObserveShared -> (ask under reservation) -> CompleteShared` against the Rust store, the same protocol Rust used
   against Go. `pen/mobile.DirectAddrCache` already implements it and is the oracle in Go tests.
4. **Lane 7 (20+ device performance) contracts, accepted on the board:** node cap 256 in the Rust store; an answered ask
   with zero direct candidates for (node, key) starts a cooldown (10 min doubling to 24 h) that suppresses relay-win
   re-asks, cleared by forget, clear and `noteNetworkChanged` (called from `GoatPenRs.forgetRelayWinners`);
   dial-driven writes are debounced about 1 s on one writer thread; forget, forgetStoredBefore and clear flush before
   they return. `InboundBatcher` keeps its parameters (2 ms, 64 frames, 256 KiB) and becomes public API.
5. **Shell location: `goat-native-controls`.** It already holds iOS `NativeSuspension` and is already a dependency of
   `GoatPenRs` on iOS. A new module would add autolinking, podspec and package plumbing for no behavior gain.
6. **Android `onBackgroundQuiesce` emission stays in `GoatPenModule`** (JS reads it there on Android); only the class
   moves. Moving the emission is L1-E work.
7. Go's own `pen/mobile` cache (32 nodes) is unchanged; Lane 7 owns that constant.

## Contracts (fixed before implementation)

### Rust core: `goat2_mobile_transport::pen::direct_hints`

```rust
pub const MAX_NODES: usize = 256;            // Lane 7
pub const TTL: Duration = 7 days;            // At and RelaysAt expire independently
pub const REFRESH_GAP: Duration = 30 s;      // least time between asks of one node
pub const REFRESH_AGE: Duration = 24 h;      // a direct win asks again past this age
pub const ASK_HOLD: Duration = 15 s;         // reservation lifetime (10 s ask + 5 s)
pub const LOAD_WAIT: Duration = 300 ms;      // a read waits this long for the file load
pub const MAX_CANDIDATES: usize = 16;
pub const EMPTY_BACKOFF_START: Duration = 10 min; pub const EMPTY_BACKOFF_MAX: Duration = 24 h;
pub const WRITE_DEBOUNCE: Duration = 1 s;

pub fn canonical_direct_candidate(raw: &str, allow_loopback: bool) -> Option<String>; // Go parseDirectCandidate
pub struct DirectHintStoreConfig { pub path: Option<PathBuf>, pub channel: ChannelTag, pub allow_loopback: bool,
  pub now_ms: Arc<dyn Fn() -> i64 + Send + Sync> }
pub struct DirectHintStore;  // Arc-shared, Send + Sync
impl DirectHintStore {
  pub fn open(cfg) -> Arc<Self>;                      // returns at once; loads the file on a background thread
  pub fn dial_token(&self, node: &str) -> String;     // "v1.<inc>.<clearGen>.<nodeGen>.<issuedMs>", memory only
  pub fn shared_hints(&self, token, node, key_b64) -> String; // Go SharedHints JSON, bare ws only, waits <= LOAD_WAIT
  pub fn snapshot(&self, token, node, key_b64) -> (Vec<String> /*bare*/, Vec<String> /*relays*/); // same data, typed
  pub fn observe_shared(&self, token, node, key_b64, phone_b64, winner: &str, raced: &str, refused: bool) -> String;
  pub fn complete_shared(&self, reservation, token, node, key_b64, phone_b64, answered: bool, direct: &str, relays: &str);
  pub fn forget(&self, node);                         // flushes the file before returning
  pub fn forget_stored_before(&self, node, at_ms: i64); // cutoff forget incl. dialAt, flushes
  pub fn clear(&self);                                // flushes (removes the file)
  pub fn note_network_changed(&self);                 // clears empty-answer cooldowns
  #[cfg(test)] fn flush_for_test / len
}
```

Semantics follow `pen/mobile/direct_addrs.go` and `direct_addrs_share.go` line for line (validEntry, fresh,
evictLocked, refusalMayForget, applyAnswerLocked with relays kept with their own age, touched/cleared load fence,
nodeGen bound `4 * MAX_NODES` raising clearGen, per-instance `inc` in tokens and reservations), except: the cap is 256;
the empty-answer cooldown (Decision 4); writes run on one lazily started writer thread that sleeps on a condvar
(no timer wakeups when idle) and writes the entries as they are at write time; file is written only after the load
finished. File format: `{"v":1,"nodes":[{node,key,addrs,relays?,at,relaysAt?,phone?}]}` sorted by node, empty
optional fields omitted (Go `omitempty`), temp file `.direct-addrs-*` in the same directory, mode 0600, rename;
the file is removed when the store becomes empty. Relays pass `wire::allowed_relays(channel, ..)`.

### UniFFI: `goat2-client-ffi` (rewrites `src/pen_direct_hints_ffi.rs`)

```rust
#[derive(uniffi::Object)] pub struct PenDirectHintCache;
#[uniffi::export] pub fn pen_direct_hint_cache_open(path: String, channel: PenChannel)
    -> Result<Arc<PenDirectHintCache>, PenHintStoreError>; // process-global: same path -> same instance,
                                                            // another path -> Err
#[uniffi::export] impl PenDirectHintCache {
  fn dial_token(&self, node_id: String) -> String;
  fn shared_hints(&self, token: String, node_id: String, noise_pub_b64: String) -> String;
  fn observe_shared(&self, token, node_id, noise_pub_b64, phone_pub_b64, winner: String, raced: String, refused: bool) -> String;
  fn complete_shared(&self, reservation, token, node_id, noise_pub_b64, phone_pub_b64, answered: bool, direct: String, relays: String);
  fn forget(&self, node_id: String);
  fn forget_stored_before(&self, node_id: String, at_ms: i64);
  fn clear(&self);
  fn note_network_changed(&self);
}
impl PenTransportManager { #[uniffi::constructor] fn new_with_direct_hint_cache(config, cache: Arc<PenDirectHintCache>) }
```

Every exported method runs under the FFI panic guard. In the manager the dial token is taken synchronously in
`open_socket` (with the existing admission epoch), the snapshot on the blocking pool bounded at 400 ms, and the
reports call the store directly (memory work; writes are on the writer thread).

### Go: `pen/mobile` and `penbridge`

`pen/mobile/direct_addrs_delegate.go` (new):

```go
type SharedDirectAddrs interface { DialToken(string) string; SharedHints(token, nodeID, noisePub string) string
  ObserveShared(token, nodeID, noisePub, phone, winner, raced string, refused bool) string
  CompleteShared(reservation, token, nodeID, noisePub, phone string, answered bool, direct, relays string) }
func NodeFromSharedHints(s SharedDirectAddrs, nodeID, noisePub, lanHints, savedRelays string) (*Node, error)
func ObserveSharedDial(s SharedDirectAddrs, token string, id *Identity, node *Node, path string, err error)
```

`ObserveSharedDial` maps the result as `ObserveDialResultFenced` does (ErrNotRegistered is not a refusal; 4401
otherwise refuses), raced = the node's direct candidates, and on a reservation asks the node in the background with
`fetchDirectAnswer` and calls `CompleteShared` with canonical lines and allowlisted relays.

`apps/mobile/modules/goat-pen/go` (penbridge):

```go
type DirectAddrStore interface { DialToken(nodeID string) string; SharedHints(token, nodeID, noisePub string) string
  ObserveShared(token, nodeID, noisePub, phone, winner, raced string, refused bool) string
  CompleteShared(reservation, token, nodeID, noisePub, phone string, answered bool, direct, relays string)
  Forget(nodeID string); ForgetStoredBefore(nodeID string, atMs int64); Clear() }
type DirectAddrOwner interface { RustStore() DirectAddrStore; CacheFilePath() string }
func SetDirectAddrOwner(o DirectAddrOwner)
```

The first hint use after `SetDirectAddrOwner` resolves once: a non-nil `RustStore()` routes `NodeWithDirectHints`,
`observedDial`, `ForgetDirectAddrs`, `ClearDirectAddrs`, `ForgetDirectAddrsStoredBefore` to it and Go never opens
the file (`SetDirectAddrCacheFile` becomes a no-op); nil makes Go open `CacheFilePath()` as today. Without an owner
(old native code, tests) behavior is unchanged. `RustDirectDialToken`, `RustDirectHints`, `RustObserveDirectDial`,
`RustCompleteDirectAsk` are removed (no caller remains).

### Native shell: `goat-native-controls`

iOS `ios/PenDirectHintOwnership.swift`, Android `.../goatnativecontrols/PenDirectHintOwnership.kt`:
`PenDirectHintProvider` (the seven store methods of `DirectAddrStore` plus `noteNetworkChanged`),
`PenDirectHintOwnership.shared` with `claimRust(make:) -> provider?` (runs `make` only when undecided),
`resolveForGo() -> provider?` (undecided becomes go), `rustProvider`, and `cacheFilePath` (iOS Caches,
Android `noBackupFilesDir`, file name unchanged). Moved here unchanged except visibility:
`NativeFrameIngress` (+`NativeFrameSink`), `InboundBatcher` (both platforms), Android `NativeSuspension`
(+`SuspensionParticipant`), `BackgroundQuiesce`, their unit tests, and the Android process-lifecycle observer that
drives `NativeSuspension` (registered in `GoatNativeControlsModule` OnCreate on the main thread, removed in OnDestroy;
`androidx.lifecycle:lifecycle-process` moves with it). `GoatPenNative.podspec` gains `GoatNativeControls` and
iOS 18.0; `goat-pen` Gradle gains the `goat-native-controls` project.

### Native wiring

- `goat-pen`: `GoatPenDirectHints` becomes the `DirectAddrOwner` adapter over the shell (and a
  `DirectAddrStore` adapter over a `PenDirectHintProvider`); OnCreate installs it with `SetDirectAddrOwner` (no I/O)
  instead of `useCacheFile()`.
- `goat-pen-rs`: `GoatPenRustHintProvider` wraps `PenDirectHintCache`; module functions `claimDirectHints()`
  (AsyncFunction, off the main thread), `forgetDirectAddrs`, `forgetDirectAddrsStoredBefore`, `clearDirectAddrs` act
  on the claimed store and fence the manager; `forgetRelayWinners` also calls `noteNetworkChanged`. The transport bridge
  builds `newWithDirectHintCache` when Rust owns, else the plain manager. `GoatPenDirectHintStore.swift/.kt`, its test
  and the `penbridge` Kotlin test stub are deleted.

### JS

`penDirectAddrs.ts` gains `claimPenDirectHintOwner()` (called once from `App.tsx` after `penTransportLaunch()`; result
"rust" | "go" kept in a `globalThis` slot like the transport launch) and routes forget/clear to one API: "rust" calls
only `GoatPenRs` (store plus manager fence); "go" keeps today's order (Rust manager fence, then Go).

## Verification plan

Fail-first: the new penbridge owner test, the Rust store file/fence tests and the JS routing test are written first
and fail on the baseline.

- Rust: `cargo test -p goat2-mobile-transport direct_hints`, `cargo test -p goat2-client-ffi` (incl.
  `tests/pen_transport_ffi.rs` hint paths), vector 06 extended with canonicalization cases and a Go-written file
  fixture read by both Go and Rust, `cargo clippy -p ... --all-targets -- -D warnings`, `cargo fmt --check`,
  `apps/mobile/modules/goat-pen-rs/scripts/check-apple-deps.sh`.
- Go: `go test ./mobile/ -run 'Direct|Shared'` in `pen`, `go test ./conformance-vectors/`, `go test ./...` in
  `apps/mobile/modules/goat-pen/go` (owner resolution: no file with a Rust owner; Go-first owner refuses the delegate).
- Mobile: vitest for `penDirectAddrs`, `linking.test.ts` (asserts no GoatPenNative / goat-mobile-pen-native), the
  native source tests (`android-lifecycle`, `native-queue`, `suspension-lifecycle`), `pnpm --filter @goat/mobile
  typecheck`, oxlint on changed files, `pnpm check:ratchets`, `node scripts/check-discipline.ts`, `git diff --check`.
- Swift: `generate-bindings.sh --check` macOS smoke if the host toolchain allows.
- NOT RUN (expected): Kotlin/Robolectric unit tests (no Java runtime on the build host), iOS prelink and Android .so
  builds and the Release Hermes simulator E2E (no Xcode on the build host); a Mac with Xcode runs the simulator proof
  before Ready.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_pen_rs_l1ab` | Phase 1 lead | L1-A, L1-B1, L1-B2 | `6f9918eeae` implementation, `d4fa9dd17e` review fixes, then this devlog update (2026-12-17); Draft PR |

## Verification Proofs

Observed on `d4fa9dd17e` by the lead (fresh runs), in addition to the follow-up section below:

- `cargo test -p goat2-mobile-transport -p goat2-client-ffi`: 135 passed, 0 failed. Clippy `-D warnings` and
  `cargo fmt --check` clean; `check-apple-deps.sh` passed for iOS, iOS Simulator and Darwin arm64.
- `go test -count=1 ./mobile/ ./conformance-vectors/` in `pen` and `go test -count=1 ./...` in
  `apps/mobile/modules/goat-pen/go` passed; `go vet` clean.
- `generate-bindings.sh --check`: deterministic bindings and the Swift 6 smoke test (moved shell files, ownership
  registry, Rust hint provider, transport bridge) passed.
- `pnpm exec vitest run` on 11 files (native source tests, `penDirectAddrs`, `platform`, `freezeGuard`,
  `penTransportSwitch`, `penTransportBridge`, `runtime.pen-startup`, `goat-pen/index`): 173 passed.
  Mobile `tsc` 0 errors, oxlint on changed TS, `pnpm check:ratchets`, discipline 0 findings, `git diff --check`.
- Fail-first: the stalled-load forget test fails with the earlier wait-then-fence barrier (stale token still current)
  and passes with the immediate fence; further red runs are listed in the follow-up section.
- Reviews (Astra 6.3, high): plan r1 FAIL (4 P1) and r2 FAIL (2 P1), fixed forward as A1-A8; code r1 REQUEST CHANGES
  (1 P1, 3 P2) on `6f9918eeae`, fixed in `d4fa9dd17e`; code r2 APPROVE (0 P0, 0 P1, no P2/P3) on `d4fa9dd17e`.
- NOT RUN: Kotlin compile and unit tests (no JDK on the build host); iOS prelink and Android .so app builds with Go
  excluded, Go only and both linked (no Xcode); the paired Release Hermes simulator proof; `ci:rust-test`,
  `ci:rust-full`, `ci:mobile`, `ci:pen`.

## Open Gaps

1. Before Ready, on a Mac with Xcode and a JDK: build iOS and Android (goat-pen-rs linked and unlinked), run the
   moved Kotlin unit tests and the new `PenDirectHintOwnership` Kotlin test, and attach the Release Hermes
   simulator screenshot of a paired machine (AGENTS.md section 8), then run the opt-in CI jobs above.
2. L1-E: relay-list preload still goes through Go at native startup (reads only the compiled list); move it and the
   LAN/network-path events to the shell. Android `onBackgroundQuiesce` emission still lives in `GoatPenModule`.
3. Lane 7: the persisted file stays at 32 nodes until older readers handle more; memory keeps 256.


## Amendments after plan review round 1 (Astra 6.3: FAIL, 4 P1) — these supersede the sections above

**A1 (P1-1, ownership race).** The launch decision is synchronous and made before any Pen call:

- `App.tsx`, right after `penTransportLaunch()`, calls the sync `claimPenDirectHintOwner()`. When the launch is not
  rolled back and `requireOptionalNativeModule("GoatPenRs")` exposes the sync `claimDirectHints()`, it calls it. The
  native function runs `PenDirectHintOwnership.shared.claimRust { pen_direct_hint_cache_open(path, channel) }`; `open`
  only spawns the loader thread, so the JS thread does no file reads. The result ("rust" | "go") is memoized in a
  `globalThis` slot and never changes for the process; a re-evaluated bundle or recreated module gets the same answer
  (the shell registry and the Rust cache are process globals; same path returns the same instance).
- Go installs its owner adapter (`SetDirectAddrOwner`, no I/O, no resolution) on every path that today calls
  `useCacheFile` / `useDirectAddrCacheFile`: iOS OnCreate, Android `lifecycleExecutor` startup, `target()` before each
  dial and every forget/clear function. Resolution happens on the first hint use inside penbridge and is irreversible.
- Every file-opening path in penbridge goes through that one decision: `SetDirectAddrCacheFile` after an owner is
  installed resolves through the owner (rust: no-op; undecided: claims go, then opens). A Go-first decision makes
  `claimRust` return nil and `pen_direct_hint_cache_open` is never called in that process.
- Go-first with Rust sockets cannot happen in practice: the claim runs at bundle evaluation, and no native code path
  uses hints before JS runs (relay preload reads only the compiled relay list). If it does happen (counted in
  `penTransportStats` as `hintStoreUnowned`), the Rust manager uses its in-memory cache for that launch: a machine
  reachable only through cached direct candidates must wait for LAN discovery or its QR direct addresses. Documented,
  no file writer added.
- The Rust transport bridge builds the manager from `PenDirectHintOwnership.shared.rustProvider`, which is set by the
  synchronous claim before any socket open can run.

**A2 (P1-2, rollback resurrection).** The persisted file never holds more than 32 entries (`PERSIST_MAX_NODES = 32`,
protocol contract unchanged): each write persists the 32 most recently answered entries (ties by node id). Memory
keeps up to 256 (Lane 7). Test: Rust writes 33+ nodes -> Go-owner launch loads -> Go unpairs the oldest persisted
node -> Rust launch reloads -> the node is absent.

**A3 (P1-3, durable forget).** `forget`, `forget_stored_before` and `clear` return `Result<(), PenHintStoreError>` and
are durability barriers: they wait for the load (bounded 5 s, else error), apply the change, then write the full
current persisted set synchronously under the serialized file lock even when the change itself was a no-op, so every
earlier debounced mutation is on disk when they return. Writes carry a sequence number taken under the state lock; a
writer never renames a snapshot older than the last written one. A failed write is returned as an error (the JS
caller rejects; never reported as durable). Tests: immediate reopen after forget, blocked rename, forget during load,
injected write failure.

**A4 (P1-4, cleanup and network change independent of sockets).** `GoatPenRs` gets AsyncFunctions on a dedicated
serial native queue: `directHintsForget(nodeId)`, `directHintsForgetStoredBefore(nodeId, atMs)` (validates finite
`atMs >= 0`; never substitutes an unconditional forget), `directHintsClear()`, `directHintsNetworkChanged()`. Each
first fences the manager when it exists (admission epoch plus relay-winner invalidation, as the adapter does today),
then runs the store operation and resolves only after it returns. `penDirectAddrs.ts` awaits them when the owner is
"rust" (no Go call); when "go", today's order stays (Rust adapter fence, then Go). `platform.ts` network change calls
`directHintsNetworkChanged` when the owner is "rust", independent of `effectiveBackend`.

**A5 (P2s adopted).** Admission is re-checked after the snapshot and before every report/complete; incarnation,
generation overflow, reservation identity, phone-key refusal, `dialAt`, touched/cleared load and independent relay
age are tested in Rust and through the Go delegate; expired or superseded reservations never touch cooldowns. Rust
accepts `"addrs":null` and `[]` for relay-only entries and writes what Go writes; canonical stored `ws://`/`wss://`,
IPv4-mapped unmapping (Go `Unmap`), bare WS handoff, channel relay filter, and node-relays-first dedup by relay key
(`DialRelays`) are preserved. Go `ObserveSharedDial` maps `path == relay.DirectLabel` to "direct" and any relay URL to
"relay". N2's provider-before-relay-preload part is deferred to L1-E (relay preload reads only the compiled list).
Tests that read moved native sources are updated: `goat-pen/tests/swift/run.sh`, `android-lifecycle.test.ts`,
`apps/mobile/src/freezeGuard.test.ts`, `go/direct_share_test.go`; `NativeFrameDecision` and every public batcher member
move; the controls Gradle project name is resolved as `linking.test.ts` resolves autolinked names.

**A6 (verification).** Added: deterministic ownership interleavings in the shell registry tests (claim-first,
Go-first, repeated claim, recreated module), pre-manager cleanup, bidirectional real-file fixtures (Go writes -> Rust
reads, Rust writes -> Go reads), the rollback resurrection test, blocked writer, network change. Go: the full
`go test ./mobile/` and `./conformance-vectors/` in `pen`, full `go test ./...` in `apps/mobile/modules/goat-pen/go`.
Rust: `cargo test -p goat2-mobile-transport --test pen_conformance_vectors` explicitly. NOT RUN on the build host and
required before Ready on a Mac with Xcode and a JDK: iOS/Android builds with Go excluded, Go-only and both linked;
Kotlin unit tests; the paired Release Hermes simulator proof; `ci:rust-test`, `ci:rust-full`, `ci:mobile`, `ci:pen`.
The PR opens as Draft for that reason.


## Amendments after plan review round 2 (Astra 6.3: FAIL, 2 P1) — fixed forward (review rounds exhausted)

**A7 (startup is never fatal and is crash-recovered).** The JS claim is wrapped so any exception leaves the owner
undecided (Go then owns on first use). `PenDirectHintOwnership.claimRust` runs `make` under its lock and leaves the
state undecided when `make` throws, so ownership never becomes half-decided. `pen_direct_hint_cache_open` and the
background loader never unwind past the FFI guard (the release profile keeps `panic = "unwind"`, root `Cargo.toml`);
a failing or panicking load yields an empty store that still honors fences and writes. Crash recovery reuses the
machine-socket switch: in a foreground launch the claim arms a separate `hintInitPending` flag in
`goat.mobile.pen_transport.v1` before the claim and clears it once the native load reports done; a launch that finds
the flag set counts it as a crash exactly like `pendingActivation` (two -> rollback latch -> no Rust claim, Go owns).
Old builds ignore the extra field. Background launches do not arm it (same rule as socket activation). Tests:
throwing native claim, claim returning false, crash during init counted, relaunch after two crashes latches.

**A8 (forget fence is immediate).** `forget`, `forget_stored_before` and `clear` apply generations, touched/cleared
load fences and the memory removal immediately under the state lock (Go `forgetLocked`, `Clear`,
`ForgetStoredBefore`), then wait for the load and the synchronous write. On timeout they return an error but the
deletion stays pending: the load fence keeps the node out and the writer persists the removal after the load.
Test: a loader blocked past both the 5 s store bound and the 2 s JS sign-out bound; afterwards neither memory, the
rewritten file nor a fresh reopen contains the node.

## Implementation review follow-up on 6f9918eeae823fed682b1cc8789d82b1e8be184d

The following changes supersede A1, A4, A7 and A8 where they overlap.

- Send one array for Rust-owned unpair or sign-out. Both native modules validate the cutoff before any fence,
  invalidate each manager entry in memory and call one UniFFI operation. The store applies the full set under one
  lock before waiting on load or disk. Keep the Go delegate's single-node API and the Go-owned cleanup sequence.
- Distinguish a non-durable launch from a failed durable arm. In the latter case leave ownership to Go.
  Remember completed loads whose marker could not be cleared and retry on health or foreground without clearing
  a still-running loader or an outstanding socket marker.
- Replay the real Go responder's relay answer through a file-backed cache and reopen it for a direct-only dial.
  Allow loopback only in the host test fixture. Keep production path ownership and loopback policy intact.
- No Swift, Kotlin or JS caller uses the Go cache path setter. Remove its gomobile export and open files only
  through the installed owner's first resolution. Recheck the FIFO and reinstallation cases using that path.

Verify the stalled loader, transient persistence failures, responder restart and native API boundaries first,
then rerun both Rust crates, both Go scopes, bindings, mobile tests and repository checks.

### Fail-first evidence

- `cargo test -p goat2-mobile-transport --lib batch_cutoff_fences` using the serial single-node API
  failed with the second token “still current” after the first barrier timed out. The same stalled loader
  now exercises the batch method and proves stale tokens, rejected late completion and removal from the
  merged state, rewritten file and reopened store. The fixture uses a 50 ms barrier and holds the loader
  until after the timeout and the attempted late completion.
- `cargo test -p goat2-client-ffi --test pen_transport_ffi relay_answer_persists` initially failed with
  “no authenticated direct answer persisted” using the production opener, which excludes the loopback
  responder. The host-only non-UniFFI opener allows the real responder and a fresh file read on restart.
- In `apps/mobile`, `pnpm exec vitest run src/connection/penDirectAddrs.test.ts modules/goat-pen-rs/linking.test.ts`
  reported 8 failures and 28 passes before the fixes. Two individual native calls replaced the expected array,
  both bridges still used scalar arguments, the Go setter was exported, three failed durable reads or writes
  still claimed Rust and two clear retries left the marker set. The updated queue check verifies both manager
  fences and exactly one batch store call for each cleanup on both platforms.

### Working-tree checks

- `cargo test -p goat2-mobile-transport -p goat2-client-ffi` passed 135 tests (80 FFI, 55 transport),
  0 failed, 0 ignored. The 10 Pen FFI tests include relay learning and the direct-only restart.
  `cargo clippy -p goat2-mobile-transport -p goat2-client-ffi --all-targets -- -D warnings` and
  `cargo fmt --check` exited 0. No debug bundles in the worktree's test dependencies.
- In `apps/mobile/modules/goat-pen-rs/scripts`, `bash check-apple-deps.sh` passed for iOS, iOS Simulator
  and Darwin arm64. `./generate-bindings.sh --check` produced deterministic default output and passed the
  Swift 6 smoke test. Checked the generated array and cutoff signatures in both languages.
- In `pen`, `go test -count=1 ./mobile/ ./conformance-vectors/` passed both packages. In
  `apps/mobile/modules/goat-pen/go`, `go test -count=1 ./...` passed. In both directories
  `go vet ./...` exited 0 and `gofmt -l .` listed no files.
- In `apps/mobile`, `pnpm exec vitest run modules/goat-pen-rs/linking.test.ts src/connection/{penDirectAddrs,penTransportSwitch,penTransportBridge,platform,penMachines}.test.ts src/freezeGuard.test.ts`
  passed 113 tests across 7 files. `pnpm --filter @goat/mobile typecheck` and
  `node tools/oxlint-plugin-goat2/node_modules/oxlint/bin/oxlint` on all four changed TypeScript files exited 0.
- `pnpm check:ratchets` passed (Rust files over 1000 lines stayed at 134/134).
  `node scripts/check-discipline.ts HEAD` reported 0 findings and `git diff --check` was clean.
- NOT RUN: Kotlin and Android builds (no JDK), Xcode and Release Hermes simulator proof (no Xcode).

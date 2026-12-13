# Mobile: 10-15 s freeze on warm resume, native layer audit (ResumeFreeze-L1)

## Goal
A return to GOAT Mobile from another app, or a screen unlock, never blocks the iOS/Android main thread or the JS
thread in native code: the native lifecycle hooks, the Pen bridge, the conversation cache, the Rust client core and
the native thread feed hand their work off and return. Reported on a real device (2026-12-14): cold launch is fast,
warm resume froze the UI for 10-15 s. Three lanes split the work: L1 (this entry) owns `apps/mobile/modules/**`,
`apps/mobile/src/native/**` and `crates/goat2-client-core/**`; L2 owns `src/connection`, `src/persistence` and
`packages/client-runtime`; L3 owns `App.tsx`, `AppProviders.tsx`, `src/state` and `src/features`.

## Baseline & Audit Evidence
Baseline `origin/goat2` at `ee3d6f25e56` (2026-12-14). Every path below was read at that commit (inferred from code
unless marked observed). The 2026-12-10 fixes in [2026-12-10-mobile-foreground-resume-freeze.md](./2026-12-10-mobile-foreground-resume-freeze.md)
(GoatPen calls off Expo's shared queue, the relay tunnel's close handshake off the caller, bounded idle-session close,
direct-address cache file I/O off dial paths) are on this baseline and were checked again.

### Lifecycle hooks: none waits on another thread
- iOS `NativeSuspension` (`apps/mobile/modules/goat-native-controls/ios/NativeSuspension.swift:147-229`): every hook takes
  the registry lock for a state update and a participant snapshot, then `queue.async`; the background task ends on
  `endQueue.async`. Called from `GoatBackgroundGraceSubscriber` (app delegate) and `GoatBackgroundQuiesceModule`
  (`GoatBackgroundQuiesceModule.swift:47-63`), both on main. The one place the lock covers participant work is
  `register` (`:105-120`): a participant registered while the app is in the background runs its `didEnterBackground`
  catch-up under the lock. The only participant is the conversation cache, registered once per process on its own
  queue before it opens a file, so that catch-up closes nothing (no connection yet) plus at most three file-attribute
  writes; a main-thread hook can wait for that once, for milliseconds. Not a 10-15 s path; left as is (changing it
  would weaken the "caught up before register returns" rule that keeps a background-started cache closed).
- Android `NativeSuspension` (`apps/mobile/modules/goat-pen/android/src/main/java/expo/modules/goatpen/NativeSuspension.kt:65-121`):
  same shape; ProcessLifecycleOwner events from `GoatPenModule.kt:121-127` only record state and `executor.execute`.
- `BackgroundQuiesce` (Android `BackgroundQuiesce.kt`, iOS `GoatBackgroundQuiesceModule.swift`): foreground cancels two
  scheduled marks; no wait.
- GoatPen LAN discovery (`apps/mobile/modules/goat-pen/ios/PenLANDiscovery.swift:62-106`, Android `PenLanDiscovery.kt:93-120`):
  pause/resume/network changes are queued to the discovery queue; the NWBrowser/NWConnection resolutions are bounded
  (3 s) and asynchronous; `candidates(for:)` is only read from dial bodies on the I/O queue.
- Terminal and keyboard-command views: `willEnterForeground`/`didBecomeActive` flip a visibility flag or reclaim first
  responder.

### Conversation cache (SQLite): bounded, never on main or JS
- `GoatConversationCacheModule` (iOS/Android) runs every call on its own serial queue; lifecycle calls run on
  NativeSuspension's queue. `did_enter_background` drains for `drain_budget_ms` and then interrupts
  (`crates/goat2-client-cache/src/cache.rs:355-460`, `busy_timeout` 50 ms); a load or save during a phase that refuses
  work returns a deferral at once (miss), it does not wait for the resume.

### Pen (Go) and the relay tunnels
- Aside research point 1 (a 15 s post-sleep stall on a pre-sleep tunnel): a tunnel counts as stale when the wall clock
  moved more than the monotonic clock (device sleep) or nothing arrived for `PingInterval + 15 s`
  (`pen/internal/relay/tunnel.go:510-512`), and every foreground resume calls `evictPenTunnelSessions`, which runs
  `mobile.RetireTunnels()` (`apps/mobile/modules/goat-pen/go/session_pool.go:76-79`) on the module's I/O queue.
  Retire only marks and unlinks; the close handshake runs in a goroutine (2026-12-10 fix). Whether a dial issued in
  the same resume tick races ahead of that eviction is decided by the JS caller order (L2 scope; reported there).
- Every GoatPen AsyncFunction that can wait runs on the module's concurrent I/O queue or a socket send queue
  (`native-queue.test.ts:13` guard, green on baseline). Socket writes are bounded (15 s write timeout) on the socket's
  own send queue, closes are bounded by `closeHandshakeTimeout` and run on the I/O queue.
- Aside research point 3 (protected data after unlock): the approval key's keychain reads run on the I/O queue and
  treat `errSecInteractionNotAllowed` as "present" (`GoatPenModule.swift:1120`); cache files use
  `completeUntilFirstUserAuthentication`. No main-thread keychain or protected-file access on resume.

### Rust client core (UniFFI) on the JS thread
- `GoatPenRs` exposes synchronous `Function`s (`apps/mobile/modules/goat-pen-rs/ios/GoatPenRsModule.swift:76-110`) that take
  the engine's state mutex for one short call (`crates/goat2-client-ffi/src/engine.rs:444-523`). The reader thread
  decodes a frame outside that mutex and holds it only to apply it; no I/O, `block_on` or listener call runs under it
  (`NativeFrameIngress.route` copies the sink and calls it after unlocking, `NativeFrameIngress.swift:79-85`).
  `crates/goat2-client-core` itself holds no lock and does no I/O. No change needed.

### Native thread feed: main-thread cost of a catch-up batch (found, fixed)
- Observed (baseline, Mac Catalyst run of the shipped Swift sources, `tests/ios/ViewTests.swift` `checkCatchUpBatch`):
  a catch-up batch of 937 ops on a 3000-row feed (a new row after every third row, 200 removals, 50 reloads) took
  **188.6 ms** on the main thread. Two causes, both O(rows x ops):
  - `FeedModel.Work` re-indexed every row position after each insert and each remove
    (`apps/mobile/modules/goat-thread-feed/ios/FeedModel.swift:297,350` at baseline);
  - `GoatThreadFeedView.update` inserted new rows into the diffable snapshot one by one
    (`GoatThreadFeedView.swift:192-200` at baseline; a scratch benchmark of the same snapshot calls: 5000 interleaved
    inserts 334 ms, a rebuild of 5000 ids 0.9 ms).
- Android reset path built `after.toSet()` once per row (`GoatThreadFeedView.kt:219` at baseline): O(rows^2) on main
  for every `resetWindow`, the batch the projector sends after the native feed refuses one (a revision gap).
- These scale with thread length and the size of what arrived while backgrounded; on a phone (slower than the Mac)
  a long thread adds hundreds of ms per catch-up batch. They are a resume contributor, not by themselves the 10-15 s.

## Decisions
- iOS `FeedModel`: a batch's first insert or remove switches the batch to an id-linked order (`LinkedRows`); each
  structural op costs the rows it names, and `finish()` lays the order out and indexes it once. Streaming batches
  (appendText, replaceText, updateItem only) keep the array path. Same results as before: the shared fixtures and
  every model test pass unchanged.
- iOS `GoatThreadFeedView.update`: when rows were inserted or removed the snapshot is rebuilt from the model's ids in
  one step and the data source diffs it; reloads and reconfigures are marked as before. `listInsertions` (iOS) had no
  other caller and was removed.
- Android `GoatThreadFeedView.update`: the reset builds its kept-id set once.
- Not changed: NativeSuspension (see above), GoatPen queues and Go (covered by the 2026-12-10 fixes), the conversation
  cache and `goat2-client-core` (no blocking path found).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/92be6d03` | ResumeFreeze-L1 | native feed catch-up cost, audit | see PR (2026-12-14) |

## Verification Proofs
- Observed: Mac Catalyst run of the goat-thread-feed harness (the step 2 of `tests/run-ios.sh`) on the baseline
  sources with the new `checkCatchUpBatch`: 345/345 checks passed, catch-up batch 188.6 ms.
- Observed: same harness with the fix (final head, after the gate fix below): 347/347 checks passed, catch-up batch 76-85 ms (the model's share fell from
  about 110 ms to 2.3 ms; the rest is UIKit's own diff, apply and layout of 3637 items); streaming append p50 0.99 ms,
  p95 1.25 ms (unchanged).
- NOT RUN: `tests/run-ios.sh` step 1 (iOS simulator SDK compile): this build machine has Command Line Tools, no Xcode.
- NOT RUN: Android Kotlin compile and `run-kotlin.sh` (no kotlinc, Gradle or Android SDK on this build machine).
- NOT RUN: on-device resume repro.

## Open Gaps
1. Android `FeedModel.kt` still re-indexes per structural op (same O(rows x ops) as iOS had); port `LinkedRows` once a
   Kotlin toolchain can run `tests/run-kotlin.sh`.
2. The 10-15 s itself was not reproduced in the native layer; L2/L3 own the JS paths (socket silence watchdog, resume
   ordering of `evictPenTunnelSessions` before the first dial, JS-thread work on AppState "active").


## 2026-12-14 dual gate (opus-5-5 via Codex, gemini-4-neon via Antigravity) on `1ffd5530e6`
- Both reviewers confirmed the audit: no 10-15 s main-thread, JS-thread or Expo shared-queue wait in the native layer
  at `ee3d6f25e56` (each `MAY_RUN_ON_EXPO_QUEUE` entry traced through Go; `AckRelay`'s `ackMu` is only taken on the
  I/O queue).
- Both found the same diff bug (opus P2, neon P1): a batch whose only structural change is a reload that moves its row
  (remove + insert of one id elsewhere) did not rebuild the snapshot, so the list kept the old order. Fixed: the
  rebuild also runs when `diff.reloaded` is not empty. RED (with the old condition, observed): "a moved reload takes
  its new position: [u1, st1, a1]"; GREEN: 347/347 checks.
- P3s taken: `LinkedRows.link` spells out the double optional; the catch-up check now requires the reloaded row's
  cell instead of accepting nil (the helper scrolls until estimated heights settle).
- P3 not taken: a single-op structural batch now builds the linked order (three dictionaries over the rows) where it
  used to insert into the array once; under a millisecond at 3000 rows, and one code path is simpler to keep correct.


## 2026-12-14 dual gate round 2 on `eace55dbe2`
- opus-5-5 (Codex) APPROVE and gemini-4-neon (Antigravity) APPROVE, no P0/P1. Both re-ran the Mac Catalyst harness:
  347/347; with the old condition put back only the moved-reload check fails (346/347).


# Android-Opt-1: Android thermal, battery, lifecycle, terminal occlusion and cold start

## Goal
Bring the Android app to the same background, battery and cold-start behavior iOS already has: peer sockets
and Pen pings stop shortly after the app leaves the screen, LAN discovery browses only in short foreground
windows and can upgrade a relay session to LAN, Recents and the notification shade count as inactive, the
terminal renders at most once per frame and not at all while hidden, and module startup does no Go or disk
work on the creating thread.

## Baseline & Audit Evidence
Baseline: origin/goat2 9613e0d610 (includes #5194, #5191, #5192). Findings inferred from reading code at that
commit:

- React Native pauses JS timers when the Android host pauses, so `MOBILE_BACKGROUND_PEER_RELEASE_MS` (10 s,
  `apps/mobile/src/connection/one-hop-demand-loop.ts`) and `DIRECT_SOCKET_BACKGROUND_CLOSE_MS` (30 s,
  `apps/mobile/src/connection/mobile-socket-governor.ts`) never fire in the background on Android.
- `apps/mobile/modules/goat-pen/android/.../PenLanDiscovery.kt` browses continuously, also in the
  background, has no resolve timeout and no network-change reset; `addLanCandidateListener` and
  `lanDiscoveryStatus` in `apps/mobile/modules/goat-pen/index.ts` are no-ops on Android.
- `apps/mobile/src/lib/appState.ts` listens only to `change`; Android reports Recents and the shade as
  `blur`/`focus`.
- Android terminal: every `writeOutput` chunk feeds, snapshots and redraws on the UI thread; the cursor blink
  timer keeps running while hidden.
- `GoatPenModule.kt` `OnCreate` loads the Go runtime and reads SharedPreferences on the creating thread;
  `GoatWidgetExpiryModule` runs SharedPreferences and AlarmManager calls on the JS thread.

## Decisions
- The release policy stays in JS. Native Android emits `onBackgroundQuiesce` at the JS policy marks (10 s and 30 s)
  after host pause; JS runs any release whose wall-clock deadline passed (1 s tolerance), idempotent with its frozen
  timers. A structure test keeps the native marks equal to the TS constants.
- Terminal output is still fed per chunk (byte order and device-query replies unchanged, JNI handle stays on the UI
  thread like every other caller); only snapshot, decode and draw are coalesced per Choreographer frame and gated on
  `onVisibilityAggregated`.
- No blocking waits in module sources (`src/freezeGuard.test.ts`): GoatPen startup and teardown share one lifecycle
  thread, and LAN discovery publishes immutable snapshots for callers instead of making them wait on its thread.
- Before API 34 a timed-out NSD resolve cannot be cancelled and Android resolves one at a time, so the resolver stays
  reserved until it answers, capped at 30 s.
- Kotlin timing and state logic lives in Android-free classes (`LanDiscoveryCore`, `BackgroundQuiesce`,
  `TerminalRenderScheduler`, `TerminalMemoryTrim`, `TerminalFrame`, `TerminalOutputBuffer`) so plain JVM tests run
  on a host without the Android SDK; Android wiring is covered by TS structure tests that read the sources.
- The parallel implementation slices stopped after partial work four times, so the lane finished the slices itself;
  the independent review stayed with gpt-6.1-terra (high).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_android-opt-1 | Android-Opt-1 lane | this entry | rebased on origin/goat2 3eba7234a0; tip in the lane report (2026-12-11) |

## Verification Proofs
Observed on the branch tip, 2026-12-11:
- `pnpm -r typecheck` (with `NODE_OPTIONS=--max-old-space-size=8192`; apps/web's first `tsc` pass runs out of the
  default heap on a 15 GB host with or without this change) -> exit 0.
- `pnpm check:ratchets` -> pass; `pnpm check:parity` -> 0 findings; `pnpm check:i18n` -> 0 problems;
  `python3 scripts/v1-lift.py --check` -> 0 problems; `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `apps/mobile` full suite (`vp test run --project unit --project react`) -> 949 files, 8782 passed, 1 skipped, 0 failed.
- RED first: each new TS test failed on the baseline (behavior or missing API) and passes now.
- Kotlin JUnit with a standalone Kotlin 2.1 compiler: LanDiscoveryCoreTest 12, BackgroundQuiesceTest 1,
  TerminalRenderSchedulerTest 4, TerminalFrameTest 2, TerminalMemoryTrimTest 1, TerminalOutputBufferTest 2 -> all pass;
  existing InboundBatcherTest 6 -> pass against the Android 14 framework jar.
- Type check against the Android 14 framework jar (Robolectric android-all): PenLanDiscovery, LanDiscoveryCore,
  PenNetworkPath, and every goat-terminal Android file except GoatTerminalModule (with compile-only stand-ins for
  three Expo view types) -> ok.
- Independent review (gpt-6.1-terra, high): no P0/P1; three P2 fixed in the follow-up commit.

NOT RUN: Gradle compile of the Android modules (no Android SDK, no gomobile AAR on the host); type check of
GoatPenModule.kt and GoatWidgetExpiryModule.kt; the existing goat-terminal Robolectric tests; Android device or
emulator runs and battery/thermal profiling; the iOS simulator screenshot the PR Evidence check expects for
apps/mobile changes (no Xcode on the host).

## Open Gaps
1. Gradle build and an Android emulator run (P1 to land): compile the modules, then check background socket release
   (sockets closed about 10 s / 30 s after Home), LAN upgrade on Wi-Fi, a terminal tab hidden and shown, and Recents
   blur flushing a draft.
2. PR Evidence screenshot from a Mac (GOAT Dev iPhone, Hermes build of the head).
3. Battery and thermal profiling on a device, before/after, with a backgrounded paired session.

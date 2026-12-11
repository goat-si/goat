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
- The release policy stays in JS. Native Android emits `onBackgroundQuiesce` at the JS policy marks
  (10 s and 30 s) after host pause; JS runs the same releases its frozen timers would have run. A structure
  test keeps the native marks equal to the TS constants.
- Kotlin timing and state logic lives in Android-free classes so it can be compiled and unit tested on Linux
  with a standalone Kotlin compiler; Android wiring is covered by TS structure tests that read the sources.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_android-opt-1 | Android-Opt-1 lane | this entry | PENDING |

## Verification Proofs
PENDING

## Open Gaps
PENDING

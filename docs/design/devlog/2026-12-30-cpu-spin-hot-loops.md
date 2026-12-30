# Timers and card scans after reconnect or loss of visibility

Audited `f4bd9ea6d89c54b419e068854b5301c0cda58c1c` on `perf/fix-cpu-spin-hot-loops`. Code through
`ff2102bfae7b889bcb98b412d1d0162fa61c4bb1` has no path in common with train #14 at `ae5a3f15fe`.
The locations below refer to the base. Counts come from focused tests and a bounded Swift probe.

| Trigger | Base evidence | Change |
| --- | --- | --- |
| Live Voice reconnect with the same token | `apps/mobile-ios/Sources/Features/Voice/LiveVoiceV2SessionController.swift:557,608–616` ignored cancellation of the old timer's sleep. The WebRTC test caught a cancelled write. The extracted loop reached the probe limit of 100 cancelled ticks. | Exit on cancellation, including a cancellation just after sleep. The probe counted zero and 28 focused Swift tests passed. |
| Missed checks | `crates/goat2-pen-node/src/runtime/failclosed.rs:100–104` replayed 50 sign-out checks after 50 missed periods. `crates/goat2-host-ws/src/ws/connection.rs:344–347,954–958` had two pings ready after 65 seconds. | One overdue check or ping, then the regular interval. The 14 Pen and three WebSocket cases passed. |
| Activity stop | `apps/mobile-android/app/src/main/java/si/goat/mobile/features/liveview/overlay/Wave11FThreadSurfaces.kt:537–540` kept a feed alive until disposal. Its binding checks for missing pushes every four seconds. | The Robolectric test counted feeds through start, stop and restart at 1, 0 and 1. All 24 cases in the class passed. |
| Drag loses capture | `apps/web/src/terminal/ghostty/surfacePointer.ts:419–424` extended selection ten more times in 800 ms. | Stop on the first tick without capture. |
| Unrelated stream or card publication | `apps/web/src/browser/agentCursorActionLabel.ts:110–122` walked cards on ten of ten unrelated frames. `apps/web/src/features/board/boardClient.ts:18–29` repeated the same fallback scan for each missing member. | Zero walks across those frames and one scan per published map on board misses. |
| Collapsed sidebar navigation | `apps/web/src/ui-state/shortcuts.ts:901–947` parsed 242 dates for 32 settled rows. | Filter collapsed rows and compute sort keys once per visible row. |

The web suite passed 220 cases, including zero hidden timers for permissions, presence and cloud sessions.
The four performance allowances fell by nine sites. The sign-in, temporary session expiry, lease and
transport timers have background responsibilities. The audit found no sustained closed-receiver spin
in the examined Codex actor or Pen FFI reader. No wire format, clock period or visual design changed.

NOT RUN: Linux-only desktop idle CPU sampling on this Mac, physical devices, release and full workspace suites.

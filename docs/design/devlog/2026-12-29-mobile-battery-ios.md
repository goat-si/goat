# Mobile battery drain: iOS measurement and diagnosis (phase 1)

## Goal
Find out whether the iOS app drains the battery, where, and how much, before any code changes. The Android half of the same
request is measured by another lane. Any later fix must keep notifications, live updates, reconnects, background behaviour and
multi-machine sync as they are.

## Baseline & Audit Evidence
Commit `8d6554eaa59b62c1da1026d3e63ea880f4d02933`, 2026-12-29. App: `GOAT2DevCutover`, Release configuration, 1.0.0 (33), core built
from the same commit. Device: the shared GOAT Dev iPhone simulator, iOS 27.3, driven with Phone Use. Hosts: seeded scratch hosts from
`scripts/mobile-paired-e2e.ts`, debug build of the same commit.

Each row is three 60 s windows. CPU, interrupt wakeups and the energy estimate are kernel counters of the app process
(`proc_pid_rusage`). "Network" is the number of seconds with any traffic (`nettop`, one sample a second). "Compositor" is the CPU of the
simulator's `backboardd`.

| State | CPU ms/s | Wakeups/s | Energy est. mJ/s | Compositor ms/s | Network, active s of 60 |
|---|---|---|---|---|---|
| (a) Idle, Threads tab, direct path | 1.8 to 2.5 | 19 | 0.5 to 1.2 | 0.1 to 0.2 | 59 to 60 |
| (a) Idle, Bots tab, direct path | 12.7 to 13.5 | 40 to 56 | 3.9 to 4.9 | 37 to 40 | 60 |
| (b) Streaming, run 1, first 3 windows | 33, 42, 47 | 51 to 55 | 42, 74, 107 | 8 to 10 | 60 |
| (b) Streaming, run 2, first 3 windows | 37, 45, 53 | 52 to 55 | 57, 87, 119 | 9 to 10 | 60 |
| (b) Streaming, run 3, first 3 windows (clean) | 36, 44, 54 | 53 to 56 | 46, 78, 113 | 10 to 13 | 60 |
| (b) Streaming, run 2, next 3 windows | 66, 75, 83 | 51 to 54 | 177, 217, 249 | 9 to 10 | 60 |
| (c) App in background, turn still running (clean) | 7.6, 2.6, 0.8 | 5 | 1.8, 0.6, 0.2 | 0.2 to 0.5 | 18, 0, 0 |
| (c) Screen locked, turn still running (clean) | 2.7, 0.4, 0.3 | 4 to 5 | 0.6, 0.08, 0.07 | 5 | 26, 0, 0 |
| (d) Host hung (accepts, never answers) | 1.8 to 3.1 | 19 to 20 | 0.7 to 1.9 | 0.2 to 0.3 | 9, 4, 2 |
| (d) Host stopped | 2.3 to 2.7 | 19 | 0.9 to 1.1 | 0.2 to 0.3 | 2, 3, 0 (partial) |
| (d) Three hosts stopped, one row still says Working | 5.3 to 5.7 | 20 | 4.5 to 5.9 | 32 to 35 | 9, 9, 9 (partial) |
| (e) Three machines paired, relay path | 2.2 to 2.8 | 19 | 0.7 to 2.1 | 0.2 to 0.4 | 19, 15, 20 |
| (e) Another machine selected, direct path | 2.3 to 2.5 | 19 | 0.6 to 0.9 | 0.2 to 0.5 | 60 |

How to read it:

- The simulator driver injects a pasteboard poller into the app. It uses about 1.3 ms/s in the foreground and most of the 19 wakeups a
  second, so the app's own idle CPU is nearer 0.5 ms/s. Compare states with each other; do not read the idle rows as absolute.
- After the sockets close, `nettop` lists no rows for the app. Those windows count as 0, and `lsof` showed no socket.
- "Partial": the Mac was busy and `nettop` lost samples (53 and 36 of 60 in host stopped, 50 and 57 of 60 with three hosts).
- Other builds ran on the same Mac until about 03:07. Run 1 and idle came before the worst of it. Streaming, background and offline were
  repeated afterwards. Load was never below 10, so small differences between CPU values mean nothing.

### Causes, ranked

1. **Streaming redraws the whole reply on every update (iOS).** `ThreadMarkdownProseLiveText.swift:157` calls `setNeedsDisplay()` on the
   text view after each append. UIKit passes that on to every laid-out paragraph, and the view is as tall as the reply, so finished and
   off-screen paragraphs are drawn again about four times a second. At a constant stream rate the energy estimate in run 2 rose from 57 to
   249 mJ/s in about seven minutes, and memory from 182 to 411 MB. Three runs gave the same curve. Matched 25 s samples: layer drawing went from 2.3 to 31.1
   samples a second. The stack `show(in:)` to `UITextView setNeedsDisplay` to `_UITextLayoutCanvasView setNeedsDisplayInRect` is in
   the late sample. Observed. That removing the call is enough, and safe for quote backgrounds, is not tested.
2. **The host pings every direct connection once a second (shared, host side).** `DIRECT_PING_INTERVAL` in
   `crates/goat2-pen-net/src/limits.rs:110`, sent by `pinger` in `crates/goat2-pen-net/src/direct/session.rs:333`. Idle on a direct path
   the network was active in 59 to 60 of 60 s, and most of those seconds held only the 9 byte ping and its answer. On a relay path it was 15 to 20.
   Observed. The radio cost on a real phone is inferred. The interval is what finds a dead link in 3 to 4 s.
3. **The idle bot face animates on the default first screen (iOS drawing, shared timing).** `BotFaceClock.swift` and `BotFaceMotionView.swift:121`; the
   large face runs at 60 frames a second (`packages/bot-face/rig/face-rig.json`) and sleeps after two quiet hours
   (`crates/goat2-bot-face/src/state.rs:16`). About six times the app CPU of the idle Threads tab. Observed.
4. **Diagnostics text is rebuilt on the main thread for every streamed piece (iOS).** `LiveStreamDiagnosticsStore.swift:253`, although
   only the Diagnostics page shows it. 8.6 of 23.7 busy main-thread samples a second early in a reply. Observed.
5. **A row keeps its Working spinner while its machine is offline (iOS).** `ThreadRowView.swift:377` checks the tab, the scene and
   visibility, not the connection. About 33 ms/s of compositor CPU against 0.2. Observed.
6. **Parsing the whole reply on every update (iOS).** `ThreadMarkdownRendererSegments.segments` went from 0.4 to 5.0 samples a second between
   the early and the late sample. Observed.
7. **The blank-feed rescue can loop in the background (iOS).** `ThreadFeedScrollView.swift:446`. Seen in one of two background runs, about 8 ms/s.
   It matters only while iOS lets the app run, for example with audio.

### Not a cause on iOS

- Background and screen off: Swift arms its own 10 s and 30 s timers (`GoatSuspensionDriver.swift:334`, `GoatAppBootstrap.swift:510`). All
  sockets closed within about 30 s and nothing was sent afterwards. iOS does not wait for a tick of the Rust governor.
- Reconnecting: dials back off to about one every 40 s per machine. The suspicion that the 5 s watchdog
  (`LiveGoatCoreClient+Reconnect.swift:375`) keeps resetting the backoff was wrong. A failed dial moves about 13 KB, so the cost grows with
  the number of unreachable machines.
- Several machines: one connection with three machines paired. Selecting another machine moved it.

## Decisions
- Measure the Release build. Debug Swift would inflate the CPU numbers.
- No production code changes in this phase (owner).

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `investigate/mobile-battery-drain-ios` | iOS battery lane | this entry only | based on `8d6554eaa5` |

## Verification Proofs
- `native/goat-pen-rs/scripts/build-goat-pen-rs.sh ios` -> exit 0. Release `xcodebuild` of `GOAT2DevCutover` -> BUILD SUCCEEDED. Both on `8d6554eaa5`.
- The sampler read 999 ms/s for a busy loop and 0 for a sleeping process.
- NOT RUN: a physical iPhone, so no mAh, radio or display power. NOT RUN: two machine connections at once. NOT RUN: any fix, unit
  test or independent review.

## Open Gaps
- Confirm 1 and 2 on a physical iPhone with Instruments.
- Decide on the ping interval together with the Android lane, because it is one host-side constant.

# Mobile battery drain on iOS: diagnosis (phase 1) and fixes (phase 2)

## Goal
Find out whether the iOS app drains the battery, where, and how much, before any code changes. The Android half of the same
request is measured by another lane. Any later fix must keep notifications, live updates, reconnects, background behaviour and
multi-machine sync as they are.

## Baseline & Audit Evidence (phase 1)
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

## Phase 2: fixes and what they changed

Base of the fixes: `9233d007b7` (phase 1 merged with `goat2` at `75a4448896` or later). Before and after are Release builds, on the same erased
simulator (iOS 27.3), paired with the same scratch host, one after the other on 2026-12-29 from 06:50 to 07:35. Load was 3 to 15.
One run each. The build after the fixes is `a1f7c314ee`. `9e282c398e` then only moved a class to its own file and changed tests.

| State | Windows | Before | After |
|---|---|---|---|
| Bots tab, idle for over a minute: app CPU | 3 and 6 x 60 s | 12.5 to 13.1 ms/s | 0.4 to 1.0 ms/s |
| same: compositor CPU | | 47 to 48 ms/s | 0.1 to 0.3 ms/s |
| same: energy estimate | | 2.0 to 2.6 mJ/s | 0.1 to 0.2 mJ/s |
| Streaming, minutes 1 to 5: app CPU | 5 x 60 s | 34, 41, 49, 56, 64 ms/s | 25, 26, 28, 28, 27 ms/s |
| same: energy estimate | | 33, 65, 99, 133, 165 mJ/s | 15, 17, 18, 20, 21 mJ/s |
| same: memory | | 137 to 297 MB | 103 to 110 MB |
| Host frozen, one row says Working: compositor CPU | 2 x 60 s | 30 to 32 ms/s | 0.1 to 0.2 ms/s |
| App in background during a reply, first minute | 1 x 60 s | 9.1 ms/s, 17 mJ/s, 33 s of traffic | 9.6 ms/s, 16 mJ/s, 33 s of traffic |
| same, second minute | 1 x 60 s | 1.4 ms/s, no traffic | 1.5 ms/s, no traffic |

Seen in the fixed app: a touch on an empty part of the Bots tab brought the face back to full motion, and it rested again after about a
minute. After three minutes in the background the reply was caught up and still growing within seconds. A host that was frozen for three
minutes was back online by the first check, about 30 s after it went on, and the spinner turned again. Flicks up through a growing reply showed
no blank part.

1. **Streaming (cause 1, whose explanation above was wrong).** Removing `setNeedsDisplay()` changed nothing: a test still found all 60
   paragraphs drawn for one piece. `_UITextLayoutCanvasView` marks every paragraph in the viewport on each viewport layout, and the
   viewport of a text view that does not scroll is the whole text. `ThreadMarkdownLiveViewport` narrows it while a reply grows to what is on
   the screen and half a screen on both sides, with `UITextView.viewportBounds(for:)`, public from iOS 27. One piece now draws 23 paragraphs of
   60 and 23 of 240. A scroll that leaves the drawn part draws the next one at once, and the whole text is drawn when no piece came for a
   second and at the end. **iOS 18 to 26 have no such call and draw as before.**
2. **Host ping (cause 2).** Not part of this change. The Android lane owns it.
3. **Idle face (cause 3).** It rests after 60 s, in the still picture, so nothing jumps. The clock of the iOS view does this.
   `SLEEP_AFTER_MS` in `crates/goat2-bot-face/src/state.rs` stays at two hours, because it also turns on the visible sleeping face on iOS, Android, web
   and desktop. Those three look and move as before and do not rest after 60 s.
4. **Diagnostics text (cause 4).** Written when somebody reads it.
5. **Spinner (cause 5).** It stands still while the machine is offline or connecting. The word Working stays.
6. **Parsing (cause 6).** A cheap look refuses ordinary paragraphs before the image, template and video searches. The reply is still parsed as a
   whole. The share of this fix in the numbers above was not measured on its own.
7. **Blank-feed rescue (cause 7).** It waits for the foreground.

## Decisions
- Measure the Release build. Debug Swift would inflate the CPU numbers.
- No production code changes in phase 1 (owner).
- The 60 s rest lives in the iOS view and the shared sleep time stays, so no other platform changes its look.
- Before iOS 27 the text view redraws exactly as it did, because nothing was tested there.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `investigate/mobile-battery-drain-ios` | iOS battery lane | this entry and the iOS fixes | see the PR |

## Verification Proofs
- `native/goat-pen-rs/scripts/build-goat-pen-rs.sh ios` -> exit 0. Release `xcodebuild` of `GOAT2DevCutover` -> BUILD SUCCEEDED. Both on `8d6554eaa5`.
- The sampler read 999 ms/s for a busy loop and 0 for a sleeping process.
- NOT RUN: a physical iPhone, so no mAh, radio or display power. NOT RUN: two machine connections at once. NOT RUN: any fix, unit
  test or independent review.

Phase 2, on `9e282c398e` (later commits change documents only):

- Full `GoatMobileiOSTests` on the simulator: 7930 run, 118 skipped, 49 tests fail. All 49 fail on the unmodified base too: 48 in a run
  of the failing tests, `testMachinePurgeEmptiesTheURLCaches` when its class runs. An earlier full run also failed `testEveryScrollToTheTopGoesFurtherUntilTheFirstMessage` once. It passed in five
  later runs.
- `BatteryIdleWorkTests.swift`: 13 new tests pass.
- `check-native-mobile-ratchets --ios`, `check-discipline`, `check-ratchets`, `check-surface-parity`, `check-regex-linear` -> exit 0.
- `swift build --build-tests -Xswiftc -warnings-as-errors` -> exit 0. The 20 changed Swift files compile for the simulator without a warning.
- `swift test --skip-build --skip Build26NewTaskListInboxTests` (macOS) -> 7664 run, 106 skipped, 0 failures. The class left out clicks in a Mac window and
  waited for ever for a mouse event in this session. NOT RUN: that class on macOS, and CI's `GoatMobileiOS` simulator build with warnings as errors,
  because the header folders of the locally built Rust core and of GhosttyKit collide here.
- Independent Opus review of `1b34dc2463`: no P0 or P1, two P2, six P3. Both P2 are fixed in `a1f7c314ee`. The later commits were not reviewed again.
- NOT RUN: a physical iPhone, iOS 18 to 26, iPad, VoiceOver, several machines at once after the fixes.

After a second review (`1b34dc2463..a009c261cf`, no P0 or P1) and a merge of `goat2` at `6106c3b485`:

- The three scroll observers of `ThreadMarkdownLiveViewport` use `MainQueue.run` like the feed keepers since #7741. With the old callbacks the new
  test ends the test process.
- The blank-feed rescue listens before it asks whether the app is in the background, and also hears `didBecomeActive`: the app still
  counts as in the background while it says that it will enter the foreground. With the old order the new test times out.
- `swift build --build-tests -Xswiftc -warnings-as-errors` -> exit 0. `swift test` for `BatteryIdleWorkTests` and `CrashSweepWave2Tests` -> 28 run, 0 failures.
- CI's `GoatMobileiOS` simulator build with warnings as errors -> exit 0, without the locally built Rust core, as in CI.
- Simulator, also without that core: `BatteryIdleWorkTests`, `BatteryStreamingRedrawTests`, `CrashSweepWave2Tests`, `Build28LiveTextViewTests` -> 47 run, 0 failures.
  `ThreadsListEdgesTests.swift` was left out of that build, because it does not compile without the core.
- NOT RUN after the merge: the full suites, `BatteryIdleFaceTests` (needs the core), the measurements, new captures.

## Open Gaps
- Confirm 1 and 2 on a physical iPhone with Instruments.
- Decide on the ping interval together with the Android lane, because it is one host-side constant.

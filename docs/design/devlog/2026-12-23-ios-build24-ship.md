# iOS Build 24: release

## Goal

TestFlight 1.0.0 (24) of the native iOS app, uploaded before its pull request merges. The lanes and decisions behind it are in
`2026-12-23-ios-build24-integration.md`.

## Baseline & Audit Evidence

- Built and uploaded from dbe57c71c6, which is 489e0e1c2d plus the version change to 24.
- App Store Connect build f92df4a3-266b-4af3-b363-06aa9e7b2029. Processed as valid and in testing for Internal and GOAT 2 Native
  Beta since 2026-12-23 04:56 KST.
- The first app build that links the Rust core of SN-R1 and Wave23R-R1.

## Size

| Bytes | Build 23 | Build 24 | Change |
|---|---|---|---|
| Signed IPA | 80,224,680 | 79,210,539 | 1.3% smaller |
| Archived main binary, stripped | 102,199,808 | 99,215,600 | 2.9% smaller |
| App inside the archive | 104,883,407 | 101,899,199 | 2.8% smaller |
| Rust library, device slice | 153,477,768 | 55,688,904 | 64% smaller |
| Rust library, simulator slice | 153,395,176 | 55,579,360 | 64% smaller |

Link-time optimization now takes effect in the Rust library. The app shrinks far less, because its linker already dropped most of
what the library no longer carries.

## Decisions

- goat2 71dc92717e was merged after the upload, once Build 23 had landed there as one squash (#7047). The merge used the final
  Build 23 head as its base and needed no conflict resolved by hand.
- That merge brings the iOS part of #7053 (Proactive Bot settings) and contract changes. They are not in TestFlight Build 24.
- The 40 minute limit of the Native iOS job left the branch with that merge, as decided for Build 23.

## Verification Proofs

On dbe57c71c6, the uploaded commit:

- Rust framework: 2,828 exported functions in each slice, as in Build 23. A text that only the new Rust sources contain is in the
  Build 24 binary and not in Build 23.
- Signed IPA: Apple Distribution, 1.0.0 (24), release Pen channel, signature verified.
- Release simulator app of the shipping variant: opens past the splash screen into the live UI, unpaired. No crash report.
- Release Dev variant, paired to an isolated seeded host: Bots, Threads and thread detail in Light and Dark. A tap on the moving
  GOAT face opens the chat, which failed in Build 23. The Edit message sheet opens with the text of the message.
- iOS Simulator with the Rust core linked: 2,008 tests, 13 failed. The same 13 failed in Build 23 with the same messages, and
  their causes are in `2026-12-22-ios-native-build23-release.md`. The 225 Build 24 tests in this run passed.

On 1dec724f72, with goat2 merged:

- `swift build --build-tests -Xswiftc -warnings-as-errors`: passed.
- `swift test` on the release Mac, with each test in its own process: 5,101 XCTest tests, 22 failed. Swift Testing 871 passed.
  - 17 ended in a crash. All 10 crash reports that were written stop in the Date comparisons >= and <= (Open Gaps 1).
  - 3 failed while eight tests ran at once and passed three times out of three alone.
  - 2 fail every time on that Mac. testStreamingFallbackMatchesLockedPreviewUntilFenceCloses passes in CI and on an iOS
    Simulator, so only that Mac is affected. For testTheWorkDotStopsWhenTheAppGoesAway see Open Gaps 3.
- iOS Simulator 27.0 with the Rust core rebuilt from the merged sources: 2,080 tests, the same 13 failed. The classes that crashed
  on the macOS beta were included, and none of them failed.
- Release Dev variant with that core, paired to an isolated seeded host: three taps on the GOAT face opened the chat three times.
  Bots, Threads and thread detail in Light and Dark, no crash.

The Native iOS job on af3a14586f: 5,101 tests, 85 skipped, 4 tests failed. Swift Testing 871 passed. No app code changed for them.

- testEveryPartOfAPinnedFaceOpensTheBot and testTheWorkDotStopsWhenTheAppGoesAway expect motion. Nothing moved on the runner, as in
  Build 23, where Reduce Motion was the likely reason. Both now check the behaviour for either setting.
- testP0_1E_HomeOnlyIncludeRemoteNoRedundantFleetSubAndPush1Coalesce and testReviewCommentIsNeverSentWhileConnected read what was
  sent too early. When the drain queue registers a socket before the test's hello does, that queue sends the first frames while
  the test goes on. Both now wait for the queue. With a delay added at that point both failed as in CI, and passed once fixed.

## Open Gaps

1. The app crashes where it compares dates with >= or <= on a 27.2 beta whose Foundation lacks these functions. A six line
   program without GOAT code crashes the same way on macOS 27.2 beta 26B5091g. The compiler adds a fallback for older systems, but
   that beta reports a version that should have the functions. Build 23 has this too. Not tested on an iPhone beta. Next step:
   write these comparisons with < and >, which every system has.
2. Build 24 does not know the delivery mode that #7053 added to the Proactive Bot settings. Saving those settings from Build 24
   sends them without it. What a newer host then does was not tested. The next build has the fix.
3. On macOS 27.2 beta the dot of the active work pill in a bot chat keeps pulsing after the app goes inactive, once it has
   started. Measured for 7.5 s. The integration Mac passed the same test. Not checked on an iPhone. It costs battery and breaks
   nothing else. Code: Sources/Features/Bots/Chat/GoatBotLiveStatusViews.swift, setPulse.
4. The 13 tests above still need test data that works with the Rust core linked.
5. The Native iOS job has a limit of 20 minutes, and the build and tests alone take about 19.

NOT RUN: a physical phone, real machines, the full test suite with the Rust core, sending an edited message or a fork, and formulas
and diagrams on screen in the Release app.

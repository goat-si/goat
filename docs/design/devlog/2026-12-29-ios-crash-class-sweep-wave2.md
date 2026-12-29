# iOS crash class sweep, wave 2

## Goal

Close the remaining places in `apps/mobile-ios` where the app could end itself: callbacks off the main queue, Objective-C exceptions of the
audio engine, keys a computer sends twice, positions in a text that changed, numbers an integer cannot hold, answers that come twice, and
large files read into memory.

## Baseline & Audit Evidence

Baseline `1bb282450b52822610743499283b5b689c7dae02`, audited 2026-12-29. It has both changes of the first wave (#7722, #7731). Paths are under
`apps/mobile-ios`.

| Finding | State on the baseline |
|---|---|
| Scroll observers of the bot feed | Open. The same check was still in `ThreadFeedOffsetKeeper.swift`, which the first wave was thought to have changed |
| Live voice audio engine | Open |
| Usage chart hours, usage providers | Open |
| Fleet list | The change path was fixed. The snapshot path kept a machine twice |
| Board members (three places), preview devices, memory files | Fixed by #7731 |
| Conversions fed by `LiveGoatCoreClientProjections.uint64Value` | Safe since #7731: it returns nothing above `Int64.max`. The replay gap cannot overflow for the same reason |
| `onGeometryChange` transforms | Safe: the SDK declares the parameter `@Sendable` |
| `GoatDeviceFamily` | Was read at launch, but after the app model was made. Now before it |
| `main.sync` in `SuspensionContracts.swift` | Kept. Both callers come from lifecycle notifications of UIKit and hold no lock |
| Web sign-in | Open. Both classes let go of the session as soon as it answered (FB12132525) |
| Everything else in the batch | Open |

## Decisions

1. `MainQueue.run` runs work at once on the main queue and in its next turn from anywhere else. It asks the queue and not the thread, because
   the main thread also runs the work of other queues that it waits for. The feeds and the reading settings stay synchronous on the main
   queue.
2. `LiveVoiceEngineGraph` owns the audio engine, and every change of it runs under `GoatObjCExceptionGuard`, a small Objective-C target in
   `Package.swift`. An engine that raised an exception is not used again. The call gets a new one, and ends with its reason after three in a
   row. The last owner of a call hands the engine to its queue.
3. The app has one audio session. It changes hands with a lock held, so a call that ends late cannot silence a newer one.
4. Usage adds up what has the same key. Everywhere else the latest entry wins, as in the first wave. Token counts are capped at 2^53 - 1 when
   they are read, so that sums stay in range.
5. `init(saturating:)` turns a floating point number into the nearest integer that fits, and NaN into 0. Dates that can come from a
   computer use it too, also in files the report did not list.
6. A mention token has no position in the text. The token is looked for again when an item is chosen.
7. Attachments are copied as files. A ZIP entry is written in pieces of 64 KB, and its size and checksum are checked. An entry above the
   10 MB preview limit never comes into memory.
8. `Sources/Core/ShareStaging` is compiled into the share extension and the app, as `Core/Push/Sealed` is for notifications, so the tests
   reach it.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/mobile-crash-sweep-wave2-ios` | IOS-CRASH-SWEEP-W2 | `apps/mobile-ios` | Code tip `953f265448a`, not landed (2026-12-29) |

## Verification Proofs

Xcode 27.2, shared iPhone simulator with iOS 27.0, Rust client core linked unless noted.

- New tests that use only what the baseline has (`CrashSweepWave2Tests`): on the old source 18 of 24 end the process and 6 fail. On the new
  source all 24 pass. The far edge of a remote page was added to one of them later and was not run on the old source.
- Tests of the new types (`CrashSweepWave2GuardTests`): all pass. They cannot be compiled with the old source.
- Full suite on the code tip: 8,011 XCTest cases with 51 failing, 119 skipped, and 930 Swift Testing cases with one failing. Not green, and
  no regression: 50 of the 51 and the Swift Testing case fail on the baseline too. The other one,
  `testMachinePurgeEmptiesTheURLCaches`, waits for `URLCache` to clear itself. Run alone it failed three of three times on the baseline
  and two of three here.
- `swift build --build-tests -Xswiftc -warnings-as-errors` on macOS without the core: passes. `swift test` there, before the review fixes:
  7,784 XCTest cases with two failing, and 930 Swift Testing cases passing. The two check the catalog text `%1$@% left`, and also fail on the
  baseline in the simulator. On the code tip the affected classes ran again there: 265 and 77 cases, none failing.
- Builds with warnings as errors: the simulator build of `native-ios.yml` from a clean export passes. With the
  core linked, one header warning of `GhosttyKit` is silenced.
- The app target `GOAT2NativeDev` and the target `GOAT2NativeShareExtension` build.
- `check-discipline.ts`, `check-ratchets.ts` and `check-native-mobile-ratchets.ts`: pass.
- Review by another agent: no P0 or P1. Six P2 findings, all taken. A second look at those changes had no findings.
- NOT RUN: a physical device, a headset or a change of the audio route during a call, a real web sign-in, and sharing from another app.
- NOT RUN: a Release archive.

## Open Gaps

1. Opening the microphone and what a call does when `play` or `resume` fails on live hardware have no automated test. The guard has one, with
   a real exception of AVFoundation.
2. The share extension is not embedded in the app yet. Its controller is checked by a build and by its source text.
3. With the Rust client core linked, 50 XCTest cases and one Swift Testing case fail on `goat2` itself. The CI
   job runs without the core and does not see most of them. They need a change of their own.

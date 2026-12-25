# iOS Build 28 performance (lane L3)

## Goal

Six measured costs of the native iOS app go away without a visible change: long replies stream smoothly, a running turn asks
its machine for fewer pages, and photos are not decoded on the main thread.

## Baseline

- Base: `497faf8cca` (`pr/ios-native-tf28-build28`).
- Source of the six items: the read-only Build 28 performance audit (iOS items 1, 2, 5, 6, 7 and 8).
- Observed on the base, before any change: `Build24BotsTests.testTheWorkDotStopsWhenTheAppGoesAway` fails. Three tests in
  `Build26NewTaskListInboxTests+Links.swift` (`testALinkInAQuestionOpensItsThread`, `testALinkInADecisionOpensItsThread`,
  `testALinkInThePastDecisionsOpensItsThreadAndTheRowOpensItsOwn`) do not end on the build machine. Two were sampled: they
  click selectable text, and AppKit waits for a mouse-up. The third was only run with a time limit, on this branch.

## Decisions

- **Page reads.** An open thread rests 500 ms between two reads. `requestLiveRefresh` is urgent unless the caller says otherwise,
  so the reconnect calls in other files kept their speed without an edit. Only the events of a running turn wait. An urgent
  event waits at most 80 ms, and a later plain event cannot push it back.
- **Approvals and questions.** The live notification does not say what arrived. The thread's card does, so a change of its open
  requests is urgent. If the card does not change (one question replaced by another in one update), the read waits up to 500 ms.
- **Streaming text.** `threadMarkdownIsTransient` comes from `StreamingMessageTailView` (one line in
  `ThreadMessageComponents.swift`, approved by the coordinator). The view keeps its last text and the blocks that did not change.
- **Append in place.** `ThreadMarkdownLiveText.appendsInPlace` is the switch. The text is replaced as a whole when its start or any
  attribute of the start differs.
- **The append alone was not enough.** UITextView makes its text container as high as the view. Each measurement stretched and
  shrank it, and each time TextKit laid out the whole text: about 19 of 22 ms at 16K. Behind the same switch the view now has
  its own TextKit 2 objects and a container without a lower end. This also applies to settled text.
- **Images.** Full size stays where people zoom. The composer tile, the file sheet and the avatar decode at their size in pixels.
- **Device poll.** 5 s with a device, 60 s without. A failed read is tried again after 5, 10, 20, 40 and then 60 s, because a failure
  says nothing about devices.
- **End of a reply.** The settled row reads the Rust document cache, which `finish()` fills. The second parse filled a cache that row
  does not read, so it is gone, and so is the delta buffer without a reader. `finish()` stays on the main actor: the row is drawn in
  the next frame and would otherwise parse the text again.

## Measurements

One flush through the app's own SwiftUI view on an iOS 27.3 simulator, Debug, median of 24:

| Text (UTF-16) | Replace all | Append in place |
|---|---|---|
| 4,000 | 9.4 ms | 0.7 ms |
| 16,000 | 33.4 ms | 1.2 ms |
| 32,000 | 66.7 ms | 1.5 ms |

These are simulator numbers and not frame times of a phone. The audit measured layout alone (6.66 and 0.29 ms at 16K).

## Review

Round 1 (independent, `497faf8cca..a0dc4f83dd`): no P0 and one P1. The picture of a bot's file never appeared, because its width was
measured on an empty group. A new test opens the real sheet: it failed before the fix and passes after it. Two P3 findings were
fixed (Render math switched during a reply, an old avatar shown after a new choice).

Round 2 (the same reviewer, `497faf8cca..b09d1cb7ad`): no open P0 or P1. It asked for a test with emoji cut in the middle. That
test was added afterwards and passes on the simulator, so the last commits change tests and this entry only.

## Verification

Observed on 2026-12-24. The app code is the same from `b09d1cb7ad` on.

- `swift build --build-tests -Xswiftc -warnings-as-errors`: no warnings.
- `swift test` at `b09d1cb7ad` without the three tests that do not end: 6327 XCTest tests, 88 skipped, 1 failure (the known one of
  the base), and 871 Swift Testing tests passed.
- iOS 27.3 simulator: 187 tests of the feed, text, math, composer and device poll passed at `b09d1cb7ad`, and 25 tests of this lane
  on the final test code. They compare the drawn pixels of a grown and a replaced text for lists, quotes, links, inline code,
  Korean and characters that arrive in parts, up to 8 of 255 levels. 4 was the largest difference that was looked at. A blank view
  and another text are told apart.
- With the old behaviour put back, 9 of the 17 tests written until then failed.
- 50 events in 5 s gave at most 11 page reads, and an urgent event ran within 100 ms. An hour on a fake clock gave at most 60 device
  reads without a device and 720 with one. 1,000 flushes left all 200 settled rows in the cache.
- GOAT2Native Debug for the iOS Simulator: no warnings, without the Rust core.
- check-native-mobile-ratchets passes, check-discipline has 0 findings, and the longest changed Swift file has 785 lines.

NOT RUN: a phone, Instruments, battery or network measurement, the app paired with a host, the edit menu and the selection handles
by hand, an iOS build that links the Rust core (so the single parse at the end of a reply was read in the code and not counted),
the three tests that do not end, CI, TestFlight.

## Open

- A device that an agent opens can take up to 60 s to show in the thread. It was 5 s before.
- Table cells and replies with leaked protocol tags still fill two shared caches while they stream. Both are in files of other lanes.
- `Localizable.xcstrings`, `Package.swift`, `apps/mobile` and the Rust crates are unchanged.

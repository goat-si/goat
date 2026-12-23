# 3D bot face: iOS (lane F4)

Contract: `docs/design/2026-12-23-bot-face-3d-prd.md`, sections 3, 4 and 6. The faces came to goat2 with #7165
(`29c75a6199f`). The branch `fix/bot-face-3d-ios-follow-up` corrects the first connection screen and holds the final
checks. The engine, its FFI (#7149, #7164) and the rig are unchanged here.

## What is here

Paths are below `apps/mobile-ios/Sources`.

- `Features/Bots/Tab/BotFaceMotionView.swift` and `BotFaceClock.swift`: the one moving face. A `CADisplayLink` moves it at
  60 frames per second at most, pauses while the engine rests, and one timer from `nextWakeMs` wakes it.
- `BotFaceStillView.swift`, `BotFacePicture.swift` and `BotFacePaint.swift`: the still picture of every state, the packed
  outlines as paths, and the colours of PRD 4.2.
- `BotFaceMotion.swift`, `BotFaceTrack.swift` and `BotFaceTouch.swift`: which face moves, the shared state function over
  time, and taps and drags.
- `Core/Models/BotFaceFacts.swift`: what thread cards, worker cards and the state of a computer say to a face.
- `Features/Pairing/PairingGuideFace.swift`: GOAT on the first connection screen.

## Decisions

- The sheen lies over the head and the front parts but never over the eyes, so the head and the front parts are two masked
  groups with the eyes between them.
- The engine of the face that moved last is kept, because it knows when that face last turned in full. A face that gets the
  screen back starts from the still picture and begins its state again, so it also gets a new lively minute. A new engine
  on each return was tried first: 197 of 600 working bots turned in full within 2 s and did so again when they came back.
- A failed face shakes its head once. After that it leaves the screen to faces at rest and only a touch moves it again.
- Worker counts are kept as yes or no. A number would redraw the row for each new worker and show nothing new.
- Saved bots say that their computer is being reached. The fact is set from the computer's status and is not saved.
- The greeting face appears in the same update that enables the buttons. Both ways to sign in and the whole scan card stay on
  the screen below it. "Paste pairing link" may be cut at the edge, which also shows that the page goes on. The face is
  96 points where that holds, otherwise 72, and left out when 72 does not fit or with accessibility text sizes. The keyboard
  does not count as a smaller screen.

  | iPhone | Face |
  |---|---|
  | SE (375 x 667) | none |
  | 13 mini (375 x 812) | 72 |
  | 17e, 16, 17 Pro, Air, 16 Plus, 17 Pro Max | 96 |

  Each of them keeps its size when the screen is 4 points taller or shorter.
- The size is always decided with the scan card as it is without the camera, also while the camera runs. So a scan that starts
  or is cancelled changes nothing above it. While a person scans or pairs, only another page width or text size decides again.
- The notification permission is asked for last. iOS took 10 s and longer to answer after a restart of the simulator, and the
  page stayed disabled meanwhile.
- The pairing card shows no spinner while the greeting face is there. Without the face it keeps its spinner.
- `swift test` on a Mac links no engine, so faces there are still and use the outlines the app had before.

## Checks

- `swift test` on a Mac, all of it: 6013 tests, 87 skipped, 2 failures, on the code before the review fixes. After them
  the related suites ran: 3139 tests, 15 skipped, the same 2 failures. Both also fail on `f583d51bff6`, 6 of 6 runs each:
  `Build24BotsTests.testTheWorkDotStopsWhenTheAppGoesAway` and
  `Wave11ARemoteBrowserTests.testLoadFailureRetriesByItselfWhenTheMachineReturns`.
- One earlier full run stopped with "Index out of range" at a place the log does not show. The next full run did not. The
  cause is not known. The code that reads the engine's packed outlines is not part of the Mac build.
- 33 tests on the iOS 27 simulator with the real engine and display link. In 8 s of idle: 311 frames, 311 pictures, no frame
  during rests and no SwiftUI body evaluation.
- The new tests fail without the connecting fact, without the workers, and when a failed face keeps the screen.
- App builds for the simulator, Debug and Release, with the library built from `f583d51bff6`, before the review fixes.
- Reduce Motion on the simulator: four pictures over about 3 s of idle, working, finished and a drag are equal to the pixel.
  With motion on they differ.
- Independent review in two rounds at most. Round 1 found one blocking fault, the connecting face that nothing showed.

## Measurements

Release build on the simulator of an M-series Mac, 140 points, three runs of 6000 steps for each of four faces.

| Part of a frame | p95 |
|---|---|
| Engine step through the FFI, with its picture | at most 0.017 ms |
| Paths and layers | at most 0.014 ms |

Growth of the linked arm64 app, Release for the simulator, against `a6f83724d8a`, the last goat2 commit without the engine.
Measured before the review fixes.

| Part | Growth |
|---|---|
| Rust library | 307 KB |
| Generated Swift bindings | 38 KB |
| Swift code and the rest | 126 KB |
| App without symbols | 466 KB |

The PRD limits the Rust growth per Android ABI to 150 KB and sets no limit for iOS. About 60 KB of the 307 KB are constant
data. About 100 KB are `serde_json` functions that read the rig and golden types.

## Open

- `BotsTabView` shows bots from its own saved list when a snapshot has none. They have the still idle picture while their
  computer is being reached. That file belongs to the native bot home lane. The change is
  `.connecting(through: machines)` after the filter on `preloadedOfflineBots`.
- When the app dials a computer again by itself, open screens do not hear of it until something else changes, so a row or a
  chat may keep the still idle face meanwhile. A notification at that place raised the refreshes of six redials from 7 to 12,
  so it was left out.
- Motion runs on the main thread, so a busy main thread makes the face stutter. The keyframes before it did not.

NOT RUN: a real phone. That includes the time of a step there, a 120 Hz screen and the use of power.

NOT RUN: the cost of the worker lookup with many computers and threads.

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
- How a run ended comes from the run itself, in the list from the thread card and in an open chat from the end of the run in
  its log. The host copies one from the other. Only a run that completed is celebrated. One that a person or the computer
  stopped, and one whose end is not known, leaves the face at rest. The chat used to judge by its last message, so a run that
  broke off after half an answer played the happy move, and the list did so for a stopped run. A stopped worker counts as the
  newest end and is not celebrated either.
- The drawing of a face takes no touch, so a face says itself where it can be tapped. Without that the shapes in New bot could
  not be chosen. In a row the tap still goes to the row.
- Worker counts are kept as yes or no. A number would redraw the row for each new worker and show nothing new.
- Saved bots say that their computer is being reached. The fact is set from the computer's status and is not saved.
- The greeting face appears in the same update that enables the buttons. Both ways to sign in and the whole scan card stay on
  the screen below it, with the note about the AI provider between them. "Paste pairing link" may be cut at the edge, which
  also shows that the page goes on. The face is 96, 72 or 56 points, whichever is the largest that leaves this room, and it
  is left out when 56 does not fit or with accessibility text sizes. 56 is the size of a face in an empty chat. It came with
  the note, which had left the 17e and the 16 without a face. The keyboard does not count as a smaller screen.

  | iPhone | English | Korean |
  |---|---|---|
  | SE (375 x 667) | none | none |
  | 13 mini (375 x 812) | none, 22 points short | none, 4 points short |
  | 17e | 56 | 72 |
  | 16 | 56 | 72 |
  | 17 Pro | 72 | 96, with 2 points left |
  | Air, 16 Plus, 17 Pro Max | 96 | 96 |

  Each of them keeps its size when the screen is 2 points taller or shorter. A simulator has no camera and shows a shorter
  card, so a 17 Pro simulator has the 96 point face in English.
- The size is always decided with the scan card as it is without the camera, also while the camera runs. So a scan that starts
  or is cancelled changes nothing above it. While a person scans or pairs, only another page size or text size decides again.
  The place is measured from the first way to sign in, so the cards of a running pairing do not count. After a new decision
  the page goes back to the top, unless a field has the cursor.
- The card of a link that opened the page takes the room of the face until the person answers it. Then the face comes with the
  card of the pairing. A link that opens the page as a sheet of 72 percent height leaves no room for the face.
- The app's own notification question waits from the start of the first pairing until the happy hop is over. It comes at once
  without a face, with Reduce Motion or when the page is left. If the app closes first, it comes at the next launch.
- With nothing paired when the page opened, its title stays "Pair a computer" until the page is left, also for a link.
- The notification permission is asked for last. iOS took 10 s and longer to answer after a restart of the simulator, and the
  page stayed disabled meanwhile.
- The pairing card shows no spinner while the greeting face is there. Without the face it keeps its spinner.
- `swift test` on a Mac links no engine, so faces there are still and use the outlines the app had before.

## Checks

On `54b59b0fe8`, which has goat2 up to `dd5b4d9161` (#7214), with the library and bindings built from the same code:

- `swift test` on a Mac, all of it: 6534 tests, 89 skipped, no failure.
- 81 tests on the iOS 27 iPhone simulator with the real engine and display link: the face, its facts and the pairing page,
  with the size table in English and Korean.
- App builds for the simulator, Debug and Release.
- 8 s of idle in one of these tests: 316 frames and 315 pictures, no frame during 2.25 s of rest and no SwiftUI body
  evaluation.
- In the app with a paired test host: the first pairing with the hop, the spin and then the notification question, two shapes
  picked in New bot, a new star bot, a tap and a drag on its large face, and a run that broke off after half an answer. Its
  face goes from working to failed, in the chat and in the list.

In the app on `d020cb928d`, before the merge: a run stopped by a person after half an answer goes back to rest without a
happy move, a tap on a pinned bot opens its chat, and a failed face is settled after the background and a change of tabs.

In the app on `ac2b08c661`: a tap on a row opens the chat, a vertical swipe that starts on a face scrolls, and Reduce Motion
switched on during a move stops it on the still picture.

The new tests fail without their fix: the outcome of a run in the list and in the chat, a stopped worker, and taps on a face in
a button.

Independent review: two rounds on #7165, then one for each group of later fixes. The last one, on `e04ac57051`, had no findings.
The coordinator read the fix for failed and stopped runs.

One earlier full Mac run, before #7165, stopped with "Index out of range" at a place the log does not show. It did not come back
and its cause is not known.

## The greeting face and pending layouts

SwiftUI can leave a change that is made inside a geometry callback until the next frame. The size is therefore set in its own
step after the callback. In the tests of this page a layout that was due waited for seconds, for the whole page and not only
for the face, because their window has no app around it and gets no regular frames. `window.layoutIfNeeded()` alone brought the
right face, so these tests do the due layout themselves.

This has a price: the greeting tests do the due layout themselves, so they would also pass if the size were set inside the
callback again. Only the check in the real app covers that. It was done with a paired test host and a pairing held at its code:
the system text size went from large to accessibility large, back to large and to extra large. The face left, was back in the
picture taken 1.2 s later, and stayed at the larger size.

## Measurements

Release build on the simulator of an M-series Mac, 140 points, three runs of 6000 steps for each of four faces. These times are
from the library before #7164. The time with the current library is in the text of #7205.

| Part of a frame | p95 |
|---|---|
| Engine step through the FFI, with its picture | at most 0.017 ms |
| Paths and layers | at most 0.014 ms |

Share of the linked arm64 app, Release for the simulator, by the names in the link map. Constant data without a name is not
counted, so the real share is a little larger.

| Part | Named after the bot face |
|---|---|
| Rust library | 77 KB |
| Generated Swift bindings | 43 KB |
| Swift code, with the older avatar and settings views | 323 KB |

A new comparison with goat2 before the engine says nothing any more, because goat2 changed a lot meanwhile. The last direct one,
with the library before #7164, was a growth of 466 KB for the app without symbols. #7164 made the engine smaller after that.

## Open

- When the app dials a computer again by itself, open screens do not hear of it until something else changes, so a row or a
  chat may keep the still idle face meanwhile. A notification at that place raised the refreshes of six redials from 7 to 12,
  so it was left out.
- Motion runs on the main thread, so a busy main thread makes the face stutter. The keyframes before it did not.

NOT RUN: a real phone. That includes the time of a step there, a 120 Hz screen and the use of power.

NOT RUN: the simulator tests on an iPad after `d61980b928`, where 55 of 55 passed.

NOT RUN: Low Power Mode, and several taps on a failed face in the app before it goes to the background. No failed face there
reacts to touch, so a simulator test covers it.

NOT RUN: the cost of the worker lookup with many computers and threads.

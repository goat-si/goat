# 3D bot face: the native Android app (lane F5)

Contract: `docs/design/2026-12-23-bot-face-3d-prd.md`, sections 3, 4 and 6. Branch `feat/bot-face-3d-android`. It needs
the Rust engine and its Kotlin calls (#7149).

## What is here

All paths are under `apps/mobile-android/app/src/main/java/si/goat/mobile`.

- `features/bots/face`: one canvas per face (`BotFace`), its clock (`BotFaceMotion`), the screen's one motion
  (`BotFaceArbiter`), the paint order of PRD 4.2 (`BotFacePaint`), and the way from thread cards to the shared state
  function (`BotFaceFacts`, `BotFaceStates`).
- `features/bots/tab/BotDrawnFace`: what every screen calls. `BotRosterAvatar` keeps its parameters and has one more
  optional one, the place of the face.
- `features/pairing/flow/FirstConnectionFace`: the greeting of PRD 3.6.
- `uniffiDirect` and `uniffiStub` `DirectBotFaceUniFfi`: the library calls, and the same calls without the library.

## Decisions

- A frame loads the new outlines into the same paths and raises a count that only the canvas reads. So it redraws one
  layer and recomposes nothing. While the engine rests there is a timer and no frame callback.
- Only the face that holds the motion has an engine. It closes when the motion goes to another face.
- The front of the head is opaque and drawn over the light on the back and body. It then gets its own, so each point has
  the light once and the eyes never do, without cutting the eyes out of a path.
- An editor preview asks for the motion above every other face. It always moves while visible, and still only one face
  on the screen moves.
- A failed face asks for the motion like a finished one until its shake is over. It keeps the last picture then, with the
  head down, because the still picture of the state holds the head up.
- The status of a card follows `apps/web/src/sidebar/cardShell.ts`. The thread list's own status differs: it shows a
  stopped (fenced) thread as ready. Its times are read only for a bot's own cards, because reading a time is slow and
  there can be thousands of cards.
- A bot's workers are the threads its conversation started, on every computer, as on web.
- A computer that is away gives a still face. One that connects gives the connecting face.
- First connection: today's page is about 855 dp high and fills a normal phone already. So sign in and the whole scan card
  stay on screen without scrolling, and the paste button may move down (PRD 3.6). The face is 96 dp where 52 dp stay
  visible below the scan card, which is the paste button, otherwise 72 dp where 24 dp stay visible, otherwise it is left
  out. Without the 52 dp, a phone of 360 x 780 or 360 x 800 would get 96 or 72 dp depending on 2 dp of its status bar.
  Now each size in the PRD's table is 5 dp or more from the next step, with status bars of 24 to 40 dp and navigation
  bars of 24 to 48 dp. Above a font scale of 1.3 there is no face. The title moves from the bar to below the face,
  because the PRD puts the face above the title. All of this is decided once, from the page at rest.
- A face that stops leaves its engine with the arbiter. The same bot goes on with it, in the same place or another one,
  from the still picture and after the time in between. A new engine would not know that the bot has just turned, and
  would turn again. The screen has one engine, moving or kept. It is closed when another bot starts to move or when the
  face that used it last leaves. So a bot does start afresh after another bot moved, or after its row was scrolled away.
- A touch on a failed face that has shaken its head starts from the end of the shake.
- A build without the library draws the plain still faces of before (`BotAvatar`). Hosted unit tests are such a build.
- The face of the first connection sleeps only until pairing begins. On a near network the code can come before the 0.8 s
  are over. While both show the code the face is awake and looks at the field, and it connects before and after that.
- A bot with a saved face has the ink of the roster in its chat. Only a bot without one gets its colour from its id.

## Checks

On goat2 `f583d51bff` (#7149) with this branch at `c759d22726`, on Linux. Later commits change only this file.

- `:app:testPreviewDebugUnitTest`: 5280 tests, 0 failed, 15 skipped. That build has no Rust library.
- With the Rust library built for the test machine, the 50 face and first connection tests pass and none is skipped. One
  of them reaches all eight states through the shared function.
- With the same library, `:app:contactSheetPreviewDebug` drew the faces and the bot and pairing screens. The whole task
  ran at `24276eb8fa`, and its face, bot and pairing tests again at `c759d22726`. Nine of its 119 tests fail, in
  `DemoContactSheetTest`, `RichContentEvidenceTest`, `ThreadScreenEvidenceTest`,
  `ThreadsRenderTest`, `ThreadsRosterAndEmptyRenderTest` and `WorkspaceNavigationRobolectricTest`. The same nine fail
  with the Android code of goat2 `f583d51bff`.
- No recomposition per frame: `BotFaceComposeTest` counts the changes of the recomposer while pictures are drawn, and the
  count stays the same. No frames at rest: `BotFaceMotionTest` asks the frame clock whether somebody waits for one, and
  `BotFaceComposeTest` that nothing is drawn.
- Tests that failed before their fix: a chat that did not follow how its last run ended, and a fast tilted swipe that
  turned the head instead of scrolling.
- Two rounds of independent review, no P0 or P1. The fixes for the last five P3, the waking at the start of pairing and
  the ink of the chat header came after round two. They were tested, not reviewed again.

Size of the installed, stripped library, against the same tree without the engine. The limit is 150 KB per ABI.

| ABI | with #7149 | with constant tables (`bba3260d35`, `fix/bot-face-rig-tables`) |
|---|---|---|
| armeabi-v7a | +246,424 | +85,312 |
| arm64-v8a | +325,512 | +101,448 |
| x86 | +418,552 | +122,304 |
| x86_64 | +383,440 | +111,440 |

So the limit is not met until that branch is merged. The cause was the code that parses the rig's JSON at run time.

NOT RUN: everything on the emulator (live captures, recordings, frame statistics, time per step). A person paused the
shared device. NOT RUN: time per step on a phone, TalkBack, a signed or minified release build.

## Open

- The tiles of the bot roster have 8 dp above them and a flip reaches 9.9 dp. In the first row without the search field it
  can lose about 2 dp. The row is in `BotsRosterContent.kt`, which another lane owns.
- The mouth of the star shape runs off its body and cuts the stem. That is in the shared rig.
- Web saves the colour of a bot by name, and the host proposes new bots with `zinc`. The app reads only hex colours, so
  these bots have the plain ink here and their own colour on web. That is older than this change.

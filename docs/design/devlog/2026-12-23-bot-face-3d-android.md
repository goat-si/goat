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
- A thread with answer text counts as completed in web's sidebar, also when a person stopped the run, and the face took
  that over. The face now reads `latestRunOutcome` itself, on Android and in `apps/web/src/face/faceShell.ts`. The sidebar
  keeps its status, because unread and sorting use it. A card from the phone's cache does not say how its run ended, so
  it gives a face at rest until the live card comes.
- First connection: today's page is about 855 dp high and fills a normal phone already. So sign in and the whole scan card
  stay on screen without scrolling, and the paste button may move down (PRD 3.6). The face is 96 dp where 52 dp stay
  visible below the scan card, which is the paste button, otherwise 72 dp where 24 dp stay visible, otherwise it is left
  out. Without the 52 dp, a phone of 360 x 780 or 360 x 800 would get 96 or 72 dp depending on 2 dp of its status bar.
  Now each size in the PRD's table is 5 dp or more from the next step, with status bars of 24 to 40 dp and navigation
  bars of 24 to 48 dp. Above a font scale of 1.3 there is no face. The title moves from the bar to below the face,
  because the PRD puts the face above the title. This is decided once for a screen, its bars and a text size. A camera that
  is on from the start does not delay it, and the card counts with its height at rest. When the screen changes during a
  pairing, the face keeps its size and is decided for again afterwards.
- A pairing link opens a sheet of 55 to 70 percent of the height, which has no face. Only
  `settings/environment-new?pen=` opens the whole page with a link. Its card then counts, and the size is decided for
  again when the link is cancelled. Next to that card a phone of 412 x 915 has no room for the face and one of 430 x 932
  has 72 dp. A link that comes to an open page does not change the size.
- When the screen turns, the size is decided for again and the page goes back to the top, or the bar would cut the horns.
  It stays where it is while the person types in the link field.
- The first notification question pauses the app, and it came 0.7 s after the pairing, in the middle of the happy move. The
  app root asks as soon as a computer is connected. The face now holds the question (`PhoneAlertQuestion`) from the start
  of the pairing to the end of the 4 s, and gives it free when it leaves the page. Without a face or animations nothing
  holds it. "Enable notifications" on the card counts as the question, so nobody is asked twice.
- Every pairing link carries the intent to add a machine, so that it never replaces the main one. The page then called the
  first machine "another" one. The intent stays, only the title is chosen by whether this phone had a machine.
- A face that stops leaves its engine with the arbiter. The same bot goes on with it, in the same place or another one,
  from the still picture and after the time in between. A new engine would not know that the bot has just turned, and
  would turn again. The screen has one engine, moving or kept. It is closed when another bot starts to move or when the
  face that used it last leaves. So a bot does start afresh after another bot moved, or after its row was scrolled away.
- A touch on a failed face that has shaken its head starts from the end of the shake. When such a face stops in the middle
  of a move, it shows the end of that move, with the head down.
- A build without the library draws the plain still faces of before (`BotAvatar`). Hosted unit tests are such a build.
- The face of the first connection sleeps only until pairing begins. On a near network the code can come before the 0.8 s
  are over. While both show the code the face is awake and looks at the field, and it connects before and after that.
- A bot with a saved face has the ink of the roster in its chat. Only a bot without one gets its colour from its id.

## Checks

#7162 was merged at `feea163bb6`. #7177 has what came after it. These runs are on that branch with goat2 `8a1c5612e3`
(Beta .27, #7170, #7176) and a library built from it, on Linux.

- `:app:testPreviewDebugUnitTest`: 5706 tests, 0 failed, 19 skipped. That build has no Rust library.
- With the Rust library built for the test machine, the 142 face, pairing and cross-thread tests pass and none is
  skipped. With the same library, `:app:contactSheetPreviewDebug` drew the face, bot and pairing screens again.
- No recomposition per frame: `BotFaceComposeTest` counts the changes of the recomposer while pictures are drawn, and the
  count stays the same. No frames at rest: `BotFaceMotionTest` asks the frame clock whether somebody waits for one, and
  `BotFaceComposeTest` that nothing is drawn.
- Tests that fail without their fix, with the real engine: a bot that has just turned turns again after 1 s away, and a
  touch shakes a failed head again. Also a chat that did not follow how its last run ended, a fast tilted swipe that turned
  the head instead of scrolling, and a first connection face that went away for a frame when the navigation bar changed.
  And the four findings of the last review: no face when the camera was already allowed, a size that stayed wrong after the
  screen changed during a pairing or with the camera refused, and a failed face frozen in the middle of a move. And the one
  of the review after it: no face for a whole pairing when a link opens the page. And the three of the live run: the
  question during the happy move, the scrolled page after a turn, and the title. The turn changes the window's size.
- Independent review: two rounds before `c5c0c03582`, one of the changes up to `bf6d27f19f`, and #7177 at `9ca41623d7` and at
  `2f4c587d5c`, no P0 or P1, and the fix for the P2 of the last one. The three fixes after the live run are tested, not
  reviewed.
- The live run was on the shared emulator of another machine, at `b55ce30e1b`. Its report is not part of this file.
- A `--tests` filter turns off the separate processes for Compose tests. With many bot classes in one filter, chat tests
  then fail at "Loading messages", also without this work.

Size of the installed, stripped library, against the same tree without the engine. The limit is 150 KB per ABI. The first
version parsed the rig's JSON at run time. #7164 turned it into constant tables.

| ABI | with #7149 | goat2 `3c7479401e`, with #7164 |
|---|---|---|
| armeabi-v7a | +246,424 | +85,440 |
| arm64-v8a | +325,512 | +93,256 |
| x86 | +418,552 | +122,304 |
| x86_64 | +383,440 | +111,360 |

NOT RUN here: an emulator or a phone with these last three fixes, time per step on a phone, TalkBack, a signed or minified
release build. The sizes were not measured again after #7176, which changes numbers in the rig.

## Open

- The tiles of the bot roster have 8 dp above them and a flip reaches 9.9 dp. In the first row without the search field it
  can lose about 2 dp. The row is in `BotsRosterContent.kt`, which another lane owns.

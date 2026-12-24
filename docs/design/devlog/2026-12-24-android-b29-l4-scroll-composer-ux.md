# Android: the thread keeps its place while an agent works (AND-B29-L4)

Date: 2026-12-24. Branch: `goat2_android_b29_l4_scroll_composer_ux`. Base: `275b2702ae4f4d6700a701474804a5931a928b14`.

JUN reported four faults of the open thread on the phone: the list throws a reader to the newest message, it jumps while scrolling, the
composer flickers during tool calls, and the messages jiggle while typing. This entry covers Android. All paths are under
`apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/`.

## What was wrong

Each fault was first shown by a test on the old code. The numbers are from that run (12 of 16 tests failed).

| Fault | Cause | Old behaviour in the test |
|---|---|---|
| New rows at the end jump by one row | The list was moved to the end by an effect, one frame after the new row was drawn | Row 1 at the edge for one frame, then row 0 |
| Rows fold or change their key under a reader | Compose finds the place by the key of the row at the lower edge. Without that row it keeps the number of the row | The row being read left the screen |
| A repeated key throws the reader to the newest row | Repeats were numbered from the newest row, so a new one took the plain key of the old one | From row 13 to row 0 |
| Many rows at once | Compose looks for the key only near the old number | The row being read left the screen |
| The rows are gone for a moment | The empty list lost its place | The row being read left the screen |
| A thread opened inside a tall answer | "First rows" always meant "go to the end" | Offset 700 became 32 |
| An answer grows under a finger | The place was corrected only for the newest row, and never during a scroll | 55 px for each paragraph |
| A refresh brings a message this phone sent | Any new row with a request of this phone counted as "just sent" | The reader left his row |
| The button to the end stays | Any row above the newest showed it | Shown a few pixels from the end |
| 50 tool calls | The composer read the whole state of the thread. The time of the last snapshot was part of what it draws | 50 compositions of the section and 50 of the composer |
| A new line moves the messages twice | The field grew at once, the capsule only when the draft came back from the view model | 1650, 1635, 1511 px when the draft is two frames late |

With a draft that comes back at once, the old code also grew in one step. The two steps need a busy main thread, which a run causes.
No `animateContentSize` or other animated height was found in the thread's composer.

## What changed

- `detail/ThreadFeedAnchor.kt` (new) replaces `FeedScrollAnchorGuard`. It sets the place after composition and before layout. A person at
  (0, 0) follows the end. Anybody else keeps the lowest row on screen that is still in the list. Only the button and a message sent from
  this composer go to the end.
- A row the lower edge cuts keeps its old height until the new height and the place that goes with it can be laid out together: in the
  next frame, or when the finger is lifted. Until then the added words are cut off below the edge.
- `ThreadComposerSends`: the view model says when the composer sends. The list goes to the end when the row of that message comes within
  10 s, unless the send was refused or the person scrolled since.
- Rows keep the list key they have. Rows with the same key of their own are numbered from the oldest.
- The place outlives the list while another page covers the thread, also when the row at the edge grew meanwhile.
- When a change leaves too few newer rows, the list has to be at its end. The place from before is kept for rows that come back, until the
  person scrolls, taps the button or sends. Nothing is kept from a change during a scroll.
- `ThreadUiState.forComposer()`: the composer reads the state without the messages. The bars that need them read them on their own.
- The composer and its field share one `ComposerTextFieldSynchronizer`, so both change height for the same text in the same frame.
- The feed no longer stretches at its ends (`LocalOverscrollConfiguration` is null in `ThreadFeedRefreshBox`). Pulling to refresh stays.

## Behaviour to know

- Approving a plan, a follow-up card and an edited message no longer move a reader to the end. Only Send in the composer does.
- A row that opens by a tap grows as before: the list is laid out from its end, so the rows above it move up.
- The suggestion chip above an empty composer goes away with the first character, and the messages move down by its height once.
- When less than a screen of newer rows is left after a fold, the list is at its end, because there is no other place.

- Two rows with the same key of their own (one card that shows twice) can not be told apart. An older repeat from an earlier page still
  takes the plain key, and a reader who is at the newer one goes to the older one.
- The keyboard and a taller composer move the messages up with the composer, also for a reader. The distance to the composer stays.
- The field is disabled while a message is handed over, as before. Tool calls and streamed text do not touch it.

## Checks

- `Beta29ScrollComposerStabilityTest` reads the layout inside every frame, before effects can correct it.
- Plan audit by an independent Opus 5.6 task: NEAR-PASS, four P1 findings, all taken into the design before the code.
- Code review by an independent Opus 5.6 task, two rounds. Round 1: one P1 (the lower edge between two rows) and seven P2. Round 2: that P1
  closed, and one new P1 in the fix for rows that are gone for a moment (a place from the middle of a scroll). Every P1 and five of the P2
  were first shown by a failing test or got a guard test, then fixed. The two rounds were the limit, so the last fix has its test and the
  full run behind it, and no third review.
- Full `previewDebug` unit and Compose run on `5a5cc6586eef76fe36cd18c7266d90b3fef6c083` (JDK 17, 6 GB for Gradle and for Kotlin, 2 workers): 5807 tests, 0 failed, 21 skipped. On this machine the Kotlin memory needs
  `-Pkotlin.daemon.jvmargs=-Xmx6g`, because the 2 GB in the user file wins over the `-D` option.
- `scripts/check-native-mobile-ratchets.ts`: every counter 0. `scripts/check-discipline.ts`: 0 findings.
- NOT RUN: a device or an emulator. The frame checks are Robolectric. The keyboard is a real Compose input connection, without an
  Android keyboard app behind it.
- iOS is not part of this change.

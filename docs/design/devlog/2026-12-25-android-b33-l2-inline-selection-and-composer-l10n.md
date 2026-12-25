# Android Beta .33, lane 2: selecting text in a message in place, and the composer's model button

## Goal

- A long press on the words of a message, in a thread or in Bot Chat, selects them in place with Android's own handles. It used to open a sheet.
- The actions of a message are in a compact "..." menu under it, also under a finished reply in the middle of a turn.
- In a very narrow window the tall composer still shows a readable model name, and TalkBack reads the model button in all nine languages.

## Baseline & Audit Evidence

Base `039284051d` (goat2, with Beta .32). Observed with real touches in `Beta33InlineSelectionTest` on that commit unless marked otherwise.

| Finding | Where on the base |
|---|---|
| A long press opens a bottom sheet over the message | `ThreadMessageRows.kt`, `GoatBotChatRows.kt`, `GoatBotUserBubbleText.kt`: `detectTapGestures(onLongPress)` around the bubble |
| The person's bubbles and all of Bot Chat could not be selected at all | `LocalInsideSelectionContainer provides true` without a container |
| Taking the menu away is not enough: moving the finger on, or scrolling, ends the selection | `dismissKeyboardOnTouch` clears the focus on every drag, and Compose drops a selection that loses its focus |
| A long press on a link in a reply opens the link when the finger lifts | Compose link annotations take any press |
| Words of several paragraphs were copied without a break ("bravo•charlie one•charlie two") | Compose joins the texts of a selection with nothing between them |
| Copy on a user message copied `:mark[...]` syntax | `ThreadMessageRows.kt` |
| "Copy prompt link" could not be reached in the feed (read from the code) | the rows in use never passed its handler |
| Quote reply cut everything at 400 characters | right for a whole message, wrong for selected words |
| Model name down to 2 letters at 220 dp, and English in TalkBack for 7 languages | `ThreadComposerComponents.kt`, `ThreadComposerBeta19Support.kt` |

## Decisions

- **One container for every message text** (`features/richcontent/selection/`). Its toolbar has Copy, Quote reply, Select all and Share. Quote reply is there where the
  message's own menu has it, so not on a reply that is still written or on a message that waits to be sent. It takes exactly the selected words.
- **Artifacts, pull requests and notes use the same container**, because they draw the same Markdown. They get Share and the line breaks, and no Quote reply.
- **The keyboard gesture asks who has the focus.** A drag that follows a long press and a scroll with words selected leave it alone. A tap still ends both.
- **Links:** a tap opens, a long press selects.
- **The "..." button is 48 x 48 dp.** It was 48 x 32 first. The words above it can be selected and took a finger near its upper edge. A finished reply in the middle
  of a turn grows for its menu, and a prompt's footer goes from 36 to 48 dp.
- **The words stay under the finger.** Selecting takes the focus from the composer, so the keyboard closes and the header and the composer change their height. The feed
  keeps its place until the finger lifts and then takes the new room in 200 ms (`KeepWordsUnderFinger.kt`). Compose's own scroll to a focused message is held back too.
- **Copied words follow the text.** Paragraphs, list items and table cells keep their breaks, markers and columns. The words of one list item alone come without its marker.
- **"Select text" stays in the menu** and opens the sheet with the whole message. Compose has no public call that selects a whole message in place. "Select all" is
  in the toolbar over a selection.
- **Menu labels** come from string resources in nine languages. Most were English before.
- **Model button:** the name keeps about "Gemi…". Before it gets shorter the effort goes, then the chevron, the infinity glyph and the provider's mark. The width is a
  multiple of the letter size, because Android 14 enlarges large sp values less than small text.

## Active Branches/SHAs

| Branch | Owner | Scope | Base |
|---|---|---|---|
| `goat2_android_b33_l2_inline_selection_and_composer_l10n` | Android Beta .33, lane 2 | this entry | `039284051d` |

## Verification Proofs

- `:app:testPreviewDebugUnitTest` and `:app:assemblePreviewDebug` on the code of `6dfff48b3a`, JDK 17: 6,165 tests in its two tasks, 0 failures, 25 skipped.
- Failing first: 17 of the first 19 tests failed on the base. A press in a long, cut-off reply moved the words by 148 px before its fix. With the keyboard open they moved
  by 600 px in the test when `keepWordsUnderFinger` was taken out, and by nothing with it.
- `check-native-mobile-ratchets.ts --android` and `check-discipline.ts`: 0 findings.
- Code review (Opus 5.6, high), by reading only. Round 1 on `d93d9f0641`: 1 P1, 4 P2, 7 P3. Round 2 on `23a0b0e8db`: PASS with 0 P0, 0 P1, 3 P2, 5 P3. The reviewer took
  back one finding of round 1.
- `6dfff48b3a` fixes the three P2 and three of the P3 of round 2 (tables in one message, room above cards, scrolling after a quote). It has not been reviewed by
  somebody else. The last two of these P3 fixes have no test of their own.
- Headless renders of Bot Chat and the composers, looked at in Light and Dark on an earlier state, when the button was still 32 dp high.
- Six tests of `Beta23BotsVoiceTest` failed when they ran after `Beta21FeedForkApprovalsMediaGenTest`. That test now opens a real menu and left a frame of it waiting,
  which kept later screens in the process from drawing. Its screen now plays to the end when it closes. The same order passes, as does the whole suite.

NOT RUN: an emulator or a phone (a person had paused the shared emulator), TalkBack itself, a Korean keyboard while selecting, and a measurement of streaming speed.

## Open Gaps

- (P3) An open menu moves with its message while a reply below it grows.
- (P3) A list item with a formula too wide for the line is copied with its marker twice. An item that starts with code, a table or a display formula is copied without it.
- Beta .33 lane 5 changes the same lines of `ThreadComposerComponents.kt`. Keep its line for `indicators` and this lane's `name` and `description`. Its tests still call
  `composerChipAccessibilityLabel`, which this lane removed. `Beta33ComposerModelButtonTest` covers the button in nine languages.
- Next step: select words by touch on a phone, with the keyboard open and closed, in a thread and in Bot Chat.


# iOS Build 32, lane 5: selecting text in a message in place

Branch `goat2_ios_b32_l5_inline_text_selection_ux` off `origin/pr/ios-native-tf31-build31` at `1815942bba`. Only `apps/mobile-ios` and
this file change. No Rust crate, string catalog, `GoatBotChatView.swift` or `ThreadFeedScrollView.swift` change.

The owner tried Build 31 on his iPhone. A long press on a long reply lifts the whole message into a shrunken card over the navigation
bar. He wants to press a word and drag the handles, as in Safari or Notes, if nothing that was fixed before breaks.

## Audit before coding

| | Question | What the base does | What this change has to do |
|---|---|---|---|
| Cause | Who takes the press? | `.contextMenu` on the user bubble, on the reply and on every Bot Chat bubble. The words of thread messages and bot replies are already a selectable `UITextView`. | Take the menu off the bubbles. |
| a | Does selecting move the feed? | No. In `Build32InlineSelectionTests`, focus, a range and a refresh in a scrolled-up thread leave the offset the same in every display frame. | Stay so. Real touches and a drag to the screen edge are looked at on the Simulator. |
| b | Links | The text view answers taps and link menus itself (`primaryActionFor`, `menuConfigurationFor`). | Leave both alone. |
| c | Live updates | An unchanged text is not set again, and a growing one keeps its range (`ThreadMarkdownLiveText`). | The new Quote action must not become part of the text's key, or the text would be set again. |
| d | Composer | `ChatKeyboardDismissPolicy` leaves read-only text alone. | The composer takes the focus and keeps its draft. |
| e | Blank cells | Each host makes its own text view with a positive container width. | No pool, no reparenting. New text goes through the same view. |
| f | VoiceOver | Copy and Select text are actions of the message. | Keep them. The new menu is a button of its own. |

Three gaps would lose something if only the menus went away:

- The person's bubbles in Bot Chat and failed bot replies are SwiftUI `Text`, in which iOS selects no range.
- A reply in the middle of a turn has no footer, so its actions would have no place.
- Quote reply cuts at 400 characters. That is right for a whole message and wrong for words somebody selected.

## Plan

1. `MessageSelectionQuote.swift` (new): an environment value with the action and the whole message. `SelectableMarkdownTextView` puts
   Quote reply behind Copy in the system's edit menu, with the selected words, formulas written out. An empty range quotes the message.
2. `MessageMoreMenu.swift` (new): the ellipsis `Menu` with a 44 pt target in the 30 pt footer, labelled with the existing "More options".
3. `ThreadMessageComponents.swift`: no `.contextMenu`. The same actions move into the ellipsis menu of the user footer, the reply footer
   and a footer of its own for every other message, of any role, that is not being written and has actions. A finished reply in a running
   turn and a system message are such messages. `ThreadMessageFooterView.swift` takes the menu between Read and the time.
4. `GoatBotMessageActions.swift`: the modifier draws a footer with the caller's time or delivery line and the ellipsis menu. The one-line
   work result keeps its long press, since it is a button without selectable words.
5. `GoatBotChatFeedViews.swift`, `GoatBotGenUi.swift`: the person's words and failed replies are drawn by `SelectableMarkdownTextView`.
   The person's words stay as typed, their links go to the chat's `openURL`, and their key differs from that of parsed markdown.
   Failed replies keep the danger colour through an ink that is part of the text's key. Pictures without a screen and macOS keep `Text`.
6. Quote reply takes a limit. Whole messages keep 400 characters, a selection has none.
7. Bot Chat shows the ellipsis menu whenever a message has actions, so Copy, Select text and Share stay while a reply is written. Quote
   in the edit menu appears exactly where the message's own menu has Quote reply. In a thread that excludes queued messages and replies
   being written. In Bot Chat it excludes replies being written and a chat that cannot send, and a queued message keeps it, as today.
8. VoiceOver keeps every action it has today, in Bot Chat also Retry, Edit, Cancel queued and Delete. The person's words keep their
   "You, time" label, and their links stay reachable.

Limits that stay: code blocks, tables, folds and formulas of their own are separate views, so a selection ends at them and "Select text"
covers the whole message. When a reply ends, its row changes from the live view to the settled one, and a selection in it goes away. The
base does that too.

An independent audit of this plan (Opus 5.6, high) failed the first version, because step 3 left finished replies of a running turn and
system messages without a menu. Steps 3, 5 and 7 and the limits above are the answer to it.

Stop and ask the owner if a real touch shows that selecting moves the feed, blocks a scroll or breaks a link, and UIKit offers no way out.

## What real touches showed

Checked by hand on `GOAT Dev iPhone` (iOS 27.3) in the app's demo mode, in Bot Chat and in a thread with a running turn.

- A long press selects the word in place, with the system's handles and a small edit menu. The feed stands still.
- Scrolls and flings that start on words, also on selected ones, move the feed as before.
- **Found and fixed:** with the keyboard open, a press selected another word. The text takes the focus, the keyboard closes, the feed
  moves down, and UIKit asks again for the words at the finger. `MessageSelectionTouch.swift` watches the finger without taking a touch.
  While the finger stands still and the text has moved, the text view answers with the place that was pressed.
- **Found and fixed:** a handle held at the edge did not scroll the feed. UIKit does that only for a text view that scrolls by itself. The
  same file scrolls the feed in animated steps, which both feeds count as the reader's own scroll, so nothing takes them back to the end.
- The selection on the dark bubble of Bot Chat was hard to see. It uses the blue of the dark palette in both appearances.

## What the first review and the wide Simulator run found

The review (Opus 5.6, high) of `3801326c27` failed on one point, and the run of 1,193 Simulator tests had three failures.

- **Still press at the edge (P1).** A word held within 44 pt of the edge of the feed scrolled the feed away under the finger. A press
  without a handle now needs 10 pt of travel first. The feed also stops when the end of the message is on screen, and leaves a feed
  that is being dragged alone.
- **Taller rows in a running turn.** `testALongTurnOfShortMessagesKeepsFewRowsMounted` failed. As many rows are mounted as on the base
  (64), but the menu under a one-line reply took its row from 28 pt to 68 pt, and the bound of the test follows from the height. The
  menu now sits right below the words (58 pt), and its touch target reaches only down. The test is unchanged and passes.
- **Work for every piece of a reply.** Each bubble of the person asked `viewModel.rows` whether it can be edited, and each reply read
  `cardReplies`, which every piece wrote. So all messages were evaluated with every piece. A long-press menu made that cheap. A text view
  and a menu do not. The bubble now asks about its own row, an unchanged `cardReplies` is not written, and menu and quote compare equal
  when nothing changed. `testAMessageAboveAGrowingReplyIsNotEvaluatedAgain` failed before.
- **Not from this change.** `S8P11ColumnKeyboardIOSTests` fails on the base with the same numbers.

`Build30StreamingFeedTests.testTheChatStaysAtTheEndOfAFastReply` is unreliable on the base too. While a reply grows by 600 pt per piece,
the chat is sometimes thousands of points from its end for single frames. In alternating rounds on one Simulator:

| | Base passed | This branch passed |
|---|---|---|
| Before the work per piece was taken out, busy machine | 4 of 8 | 0 of 8 |
| Final code, quiet machine | 3 of 5 | 3 of 5 |

So this change did make it worse, and does not in the second comparison. The two rows were not measured under the same load, and five
rounds are few. Lane 4 replaces the lazy stack of Bot Chat in Build 32, so the test has to be run again on the two lanes together.

## Tests first

`Build32InlineSelectionTests` (Simulator) asks every view around a message whether it would open a menu for a press on the words.
More tests cover the edit menu, the ellipsis menus in each state (running turn, system message, streaming bot reply, queued, failed, files
alone), web and thread links in the person's bubble, selecting while the composer has the focus, half-typed Hangul, and the feed's place
when a reply finishes and its footer appears, at the end and scrolled up. One source test changes with the code,
`Build20NewTaskBotMenusW5BTests` (asks for `.contextMenu`), and `Build23CapabilityMentionTests` and
`Build24ConversationBranchingTests` stay as they are and must pass. Existing classes: `Build27*`, `Build30*`,
`Build31*`, `Build15SelectableMarkdown*`, `Build28LiveText*`, `ThreadMessage*`.

## Result

The code is final at `3fd17d60f3`. Later commits change this file only.

- `swift build --build-tests`: 0 warnings. `swift test`: 6,827 XCTest tests (92 skipped) and 904 Swift Testing tests, 0 failures, without
  the three known AppKit mouse-up tests (`testALinkInAQuestionOpensItsThread`, `testALinkInADecisionOpensItsThread`,
  `testALinkInThePastDecisionsOpensItsThreadAndTheRowOpensItsOwn`).
- Simulator, 100 classes with all of `Build27*`, `Build30*`, `Build31*`, `Build32*`, `Build15SelectableMarkdown*` and `ThreadMessage*`:
  1,195 tests, 8 skipped, 1 failure (`S8P11ColumnKeyboardIOSTests`, the same on the base).
- Ratchets and discipline: 0 findings. Touched files have at most 800 lines.
- Real touches on the final code: a word held for 2.5 s with a trembling finger next to the upper edge of Bot Chat is selected and no row
  moves. Quote reply puts that word into the composer.
- Review round 2 (Opus 5.6, high) of `85b05d4f06`: PASS, 0 P0 and 0 P1. Two of its suggestions came in after it and were not reviewed: a
  handle near the edge waits 0.3 s before the feed scrolls, and the key of a menu names the chat.

Left open from the review: the menu of the reply that is being written is made anew with every piece, since its text changes.

- NOT RUN: a real iPhone. All touches were on the Simulator.
- NOT RUN: VoiceOver by ear. Tests check labels, and the actions are in the code.
- NOT RUN: an ellipsis menu held open while a reply is being written.
- NOT RUN: real touches on the edge scroll of a handle and on the menu in the middle of a turn since their last change. Tests cover both.
- NOT RUN: together with lane 4.

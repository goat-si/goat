# Android Beta .23, lane A6: message bubbles, notices and languages in a thread

Branch `goat2_android_b23_a6_thread_bubbles_errors_l10n`, based on `pr/android-native-beta22` 336e49edc6. Scope: `RM-16`, `RM-29`,
`UX-05`, `UX-07` (thread screen), `UX-08`, `UX-13`, `UX-14` and the offline notice that stayed after delivery (airplane-mode QA).

## Decisions

- **Bubbles (`RM-16`).** `UserMessageMarkdown` (`ThreadMarkdownBlocks.kt`) gives each block to `RichMarkdownDocument`, except the ones
  only this screen can style: blocks with a skill, a mention, a file, a thread link or the leading command. Code stays a code
  block, so a visual somebody pasted into a message is shown and not run. Quotes are drawn here too: the Rust parser drops the
  numbers of a list in a quote. Only display formulas are typeset, because dollar signs in a message are mostly shell variables.
  The Rust parser reports a block after its indentation, so a block is cut at the start of its line. JVM tests run the Kotlin
  parser, so a test covers that rule directly. `<goat_context>` is still removed first.
- **Long press.** `RichMarkdownDocument` makes its text selectable, which would take the long press that opens the message
  actions. Bubbles set `LocalInsideSelectionContainer`, so the press reaches the bubble.
- **Lines in the dark.** The theme's border colour is nearly the bubble's own colour in dark mode: rules, quote bars and table
  lines were invisible. A render of the bubble showed it. Bubbles use a tertiary ink at 40% for lines.
- **Notices (`UX-08`).** `ThreadNotices.kt` holds what the thread screen says, in nine languages. `ThreadViewModel` also cleans the text
  other parts hand it, so "(IOException)" disappears and a message that is itself an exception's text becomes a plain sentence.
- **Offline notice.** It ends when its own message leaves the outbox, or when the computer refuses it (the row then says why).
  A newer notice is never cleared by an older message.
- **Links in the composer (`UX-05`).** Beta .22 already collapsed them with exact offsets. Only the older `t3-thread://` form still
  showed raw. A test checks the offsets on 3,000 random mixes of Hangul, emoji and links.
- **`NO_REPLY` (`UX-13`).** `childThreadPreview` filters the two cards under a reply and the agents sheet. No file under `threads/list/`
  draws such a card.
- **Text size (`UX-14`).** Nothing in these views was below 12 sp on the base. A test now holds that.

## Known limits

- Skills and mentions inside a table cell are not highlighted. The shared table has no hook for it.
- Inline formulas stay as typed. So do images in a block that also holds a skill or mention.
- Still English: refusals from `ThreadOperationsController.kt`, `ThreadChildApprovals.kt`, `FileChangeInlineDiffLoader.kt`,
  `ThreadCompactBeforeSend.kt`, `ThreadRouteHeader.kt` (side chat) and `ThreadMessageActionSheet.kt`, and what the core client returns.
- When `/compact` before a send is queued offline, `ThreadCompactBeforeSend.kt` shows its own notice, which does not go away by itself.
- `ThreadControlActions.kt` (queue banner) and `ThreadSheetDestinations.kt` (fork, clear and model sheets) still show raw error text. They
  are outside this lane.

## Verification

- Red first: 15 of the first 19 tests in `Beta23ThreadBubblesErrorsL10nTest` failed on 336e49edc6 for the reported reasons. The other
  four hold behaviour that must not change.
- Two older tests asserted the old behaviour and were updated: `ThreadSheetsParityTest` (English literals) and
  `ThreadViewModelAndParserTest` ("IOException" in the banner).
- The first independent review passed without a P0 or P1. Its four P2 findings are fixed: indented lists, lists in quotes, dollar
  signs read as formulas, and a late send result that marked a covered thread as the one on screen. The second review also
  passed. Its one P2 is fixed: text between two "---" lines at the start of a message, quote or fold was taken for front matter
  and hidden.
- With JDK 21 `Wave12FGoatBotFullTest` fails on the narrow space Java prints before AM. It passes with JDK 17, which CI uses.
- NOT RUN: the Rust Markdown parser with these messages, emulator or phone, a live host, TalkBack. The bubble was looked at as a headless render in light and dark.
- The `cxc` command is not installed on the lane machine, so this file is the record of the loop.

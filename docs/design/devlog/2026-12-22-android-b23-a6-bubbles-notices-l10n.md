# Android Beta .23, lane A6: message bubbles, notices and languages in a thread

Branch `goat2_android_b23_a6_thread_bubbles_errors_l10n`, based on `pr/android-native-beta22` 336e49edc6. Scope: `RM-16`, `RM-29`,
`UX-05`, `UX-07` (thread screen), `UX-08`, `UX-13`, `UX-14` and the offline notice that stayed after delivery (airplane-mode QA).

## Decisions

- **Bubbles (`RM-16`).** `UserMessageMarkdown` (`ThreadMarkdownBlocks.kt`) gives each block to `RichMarkdownDocument`, except the ones
  only this screen can style: blocks with a skill, a mention, a file, a thread link or the leading command. Code stays a code
  block, so a visual somebody pasted into a message is shown and not run. `<goat_context>` is still removed first.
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
- Inline formulas and images in a block that also holds a skill or mention stay as typed.
- `ThreadControlActions.kt` (queue banner) and `ThreadSheetDestinations.kt` (fork, clear and model sheets) still show raw error text. They
  are outside this lane.

## Verification

- Red first: 15 of the first 19 tests in `Beta23ThreadBubblesErrorsL10nTest` failed on 336e49edc6 for the reported reasons. The other
  four hold behaviour that must not change.
- Two older tests asserted the old behaviour and were updated: `ThreadSheetsParityTest` (English literals) and
  `ThreadViewModelAndParserTest` ("IOException" in the banner).
- NOT RUN: emulator or phone, a live host, TalkBack. The bubble was looked at as a headless render in light and dark.
- The `cxc` command is not installed on the lane machine, so this file is the record of the loop.


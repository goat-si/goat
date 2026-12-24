# iOS Build 31, lane 1: account menu, bot drafts and polish

Status: done on the branch, not merged. Base `a372950d35` (goat2, with Build 30 as `525b0750f6`). Code tip `2f41e39615`.

## Goal

On TestFlight 1.0.0 (30) the owner saw one provider twice in the model picker: a tab for each account, and the same two accounts again as buttons in the card. This lane shows each provider once, and fixes the defects that the Build 30 device test found.

## What changed

- **Model picker.** One tab per provider. The tab carries the colour dot of the account in use when that is an added account. The card has one native menu with the provider's accounts, only when there are two or more. The button row is gone. The picker's title, search field and labels are translated.
- **Bot Chat drafts.** Unsent text is kept per bot and chat in `ComposerDraftStore`. It comes back after another tab, another chat or a restart, and Send clears it.
- **"The model is not responding".** Hidden while a secret, an approval, a question, a decision or a resend request waits for the person. Other notices still show.
- **iPad Settings.** Each row background reads the palette itself, so it follows Light and Dark in place.
- **Korean.** Drop on an unconfirmed message is 버리기. Never for auto-settle was already 안 함 in the catalog and now has a test.
- **iPad shell.** 라이브러리 fits in the tab strip. Inbox and Library show a prompt while nothing is selected. The open thread is highlighted in the list.
- **Bot Chat reading place.** A reader who scrolled up stays at their line (`GoatBotFeedPlaceKeeper.swift`).

## Cause of the reader jump

`testAReaderOfTheBotChatKeepsTheirPlace` was reported failing in 11 of 29 runs on the joined Build 30 tree. Settled rows stand in a lazy stack that guesses the height of rows off screen. A new layout of an older row makes it guess again, and everything below moves. A test that forces this moved the visible row by about 4,300 pt on the old code. The chat now notes the rows on screen when it is at rest and puts them back in the same layout pass, before anything is drawn. It does nothing while the chat follows its end, or during a drag, a fold or a jump.

## Decisions

- **Photos are not part of a kept draft.** A chat deletes its staged files when it is left.
- **A draft for another bot is stored as text**, such as `@Ops, …`. It is read back before it is saved, so it cannot reach a different bot. When the bot is gone, Send refuses the name and the words stay.
- **A chat that is open twice shows one draft.** A screen follows the other one only when nobody has typed in it since they last agreed.
- **Words of a queued edit that came too late** go above a draft for another bot, so that bot's address does not apply to them.
- **Shorter Inbox tab** in Spanish, French and Portuguese (Entrada, Réception, Entrada). The Inbox screen keeps its full title.
- **물방울 stays** as the name of the teardrop bot face, which is a shape.

## Verification

On `2f41e39615`, Mac Studio, unless another commit is named.

- **Red first.** The new tests for drafts on two screens, the queued edit and Edit on a failed message failed on `cf5c357aa5`. The forced reader test failed on the old scrolling code.
- **Clean `swift build --build-tests`:** 0 warnings.
- **Full `swift test`:** 6,710 XCTest tests, 92 skipped, 0 failures, and 904 Swift Testing tests, 0 failures. The three known hanging AppKit link tests in `Build26NewTaskListInboxTests` were left out.
- **iOS Simulator (iPhone, iOS 27.3):** compiles, and 276 tests in the picker, draft, shell and feed suites passed with 3 skipped. The compiler printed one warning, in `Build25SlowNetRenderTests.swift`, which this lane did not change.
- **iOS Simulator (iPad, iOS 27.3):** the test that switches Light and Dark with the Settings list on screen and checks the colour of every row passed 10 of 10 runs.
- **Reader tests under CPU load, on `00ae6f5e90`:** two tests, 30 runs each, 60 of 60 passed. NOT RUN: this loop again on the final code. The normal suite above includes both tests.
- **Catalog:** 0 keys dropped, 0 empty values, and every new key has nine languages.
- **Scripts:** `check-native-mobile-ratchets.ts --ios` passed, `check-discipline.ts` 0 findings.
- **Pictures.** The picker, the effort sheet, the iPad tab strip at its narrowest and the Inbox prompt were rendered in a simulator test and looked at in Light or Dark.
- **Review** (Opus 5.6, high, on `cf5c357aa5`): 0 P0, 0 P1, 4 P2, 7 P3. All P2 and five P3 are fixed; two P3 are partly or not fixed, see below. There was no second round, because nothing blocked, so no reviewer has read the fixes.
- **Merge:** no conflict with goat2 at `b27963d2f4` (`git merge-tree`). NOT RUN: build and tests of the merged tree.
- NOT RUN: the app itself on a phone, an iPad or a paired host. A real finger, VoiceOver and the open account menu were not tried.

## Open gaps

1. **iPad Settings colours.** The device test saw two rows stay white after one of two switches from Light to Dark on iOS 27.0. The old code did not show it on iOS 27.3, so the fix is a precaution. Its test passes, but it was never seen to fail. Switch a few times on the iPad with iOS 27.0.
2. **Dictation into a draft for another bot** is refused when the person leaves the chat before the words are ready. It was so before this lane.
3. **English in the picker.** Step names such as High, and values such as Full access, are still English.
4. **Small tab labels.** In a 280 pt list, German, French and Portuguese labels shrink, to about two thirds at the smallest.
5. **An unrelated test failed once in the full runs:** `testMachinePurgeEmptiesTheURLCaches` waits up to 10 s for the system to clear a URL cache.

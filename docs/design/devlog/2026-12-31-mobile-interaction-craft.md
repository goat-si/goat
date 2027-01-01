# Mobile interaction craft (MOB-CRAFT)

## Goal
Ten defects a person reported on the phone apps are gone on iOS and Android, sibling screens included, and the rules that prevent
them are written down as `MOB-CRAFT-01..09` in `DESIGN.md` §10.2 and in the GOAT skill reference `design-system.md`.

## Baseline & Audit Evidence
Baseline `a7112752fe9`, 2026-12-31. Findings are read from code (inferred) unless marked observed. iOS paths are under
`apps/mobile-ios/Sources`, Android paths under `apps/mobile-android/app/src/main/java/si/goat/mobile`.

| # | iOS | Android | Verdict |
|---|---|---|---|
| 1 Fake input | `Navigation/WorkspaceMuseDock.swift` draws a Button that looks like a field. `Navigation/WorkspaceAccountMenu.swift` `dockComposerTapped` calls `selectDetail(.goatBot())` or `startNewTask()` | `navigation/WorkspaceMuseDock.kt`, `navigation/WorkspaceShell.kt:642,644` | Confirmed on both |
| 2 Find and composer | `Features/Bots/Chat/GoatBotChatView.swift:234` draws the composer while `isFindOpen` (:281) | `features/bots/chat/GoatBotChatScreen.kt:494` while `findOpen` (:351) | Confirmed on both. Thread chat has the same shape: `isComposerSlotHidden` does not read Find (`ThreadDetailView.swift:178,743`) and Android mounts its bar in `features/liveview/overlay/Wave11FThreadSurfaces.kt:359` |
| 3 Keyboard dismissal | 98 of 119 files with a text input contain no dismissal code. Tap outside exists only in the two chat feeds (`GoatBotChatView+Scrolling.swift:153`, `ThreadFeedScrollView.swift:171`) | `dismissKeyboardOnChatTouch` and `dismissKeyboardOnTouch` are used only in the two chat feeds (`GoatBotChatTranscript.kt:309`, `ThreadFeedList.kt:104`). No `imeNestedScroll` anywhere | Confirmed on both. The file count is an upper bound, because a parent view can own the dismissal |
| 4 Search moves the list | `Features/Bots/Tab/BotsTabView.swift:46`, `Features/Threads/List/ThreadsTabView.swift:136`, `Features/Library/Memory/LibraryTabView.swift:113`, `Features/Settings/SettingsHubView.swift` (top inset) | `navigation/WorkspaceShell.kt:433,447` (`subRow`), `features/library/memory/LibraryScreen.kt:128` | Confirmed on both. Android Settings already swaps its header in place (`SettingsHubScreen.kt:146`) and is the model to copy |
| 5 Search X | The X needs text, not focus: `WorkspaceTabHeader.swift:333`, `ThreadsFilterRow.swift:223`, `ConnectAppsHeader.swift:190`, `LibraryPrimitives.swift:244`, `FleetSwitcherSheetView.swift:280`, `ComposerModelStageView.swift:223`, `SettingsSkillsSection.swift:34`. No X at all: the Settings hub field, `PullRequestAssigneePickerSheet.swift`, `PullRequestBaseBranchPickerSheet.swift`, `PullRequestMilestonePickerSheet.swift`, `SettingsChannelRoutingPicker.swift` | `GoatWorkspaceControls.kt:165`, `GoatCommonComponents.kt:127`, `FleetControls.kt:50`, `LibraryScreen.kt:135`, `GoatBotHomeFilesView.kt:383`, `SettingsLicenseScreen.kt:404`, `FleetSwitcherSheet.kt:424`, `ModelPickerStageViews.kt:377` | Confirmed on both |
| 6 Sheet titles | Centered: `GitSheetHeader`, `ComposerModelStageView` and system toolbars. Left: `ThreadOrganizeSheetHeader`, `HistorySearchSheetView`, `PRSheetTitleHeader`. Close is leading in about 60 files with `.cancellationAction`, trailing in the custom headers | Left title, trailing close: `GoatSheetHeader`, `GoatPickerSheetHeader`, `PullRequestSheetHeader`. Centered title, leading close: `GitModalSheetHeader`. Left title, leading close: `DomainHeader`, `ConnectAppsTopBar`. Text close: `GoatBotHomeSheetHeader` | Confirmed on both |
| 7 Bot Chat header | `GoatBotChatChromeViews.swift:51` (New chat) and `GoatBotChatView.swift:165` (Find) | `GoatBotChatScreen.kt:604,632,648` (New chat, Reopen, Find) | Confirmed on both |
| 8 Consent twice | See below | No AI provider consent exists. The only consent is Google's in `connectapps/GoogleDataConsent.kt` | iOS only |
| 9 New Chat and thread | `NewTaskDraftScreen.swift` has a system title and its own toolbar icons. The thread uses `ThreadHeaderToolbar` and `ThreadCompactTitle`. Bottom padding (10) and the capsule style are already shared | `NewTaskScreenHeader` (10dp sides, circle chevron, bold title) against `ThreadHeaderBar` (16dp less the slot inset, arrow, title and subtitle). Both rows are 52dp | Header chrome differs on both. The first-send jump is NOT measured yet |
| 10 Header budget | 4 in Thread (`ThreadHeaderModel.swift:188`), 3 in New thread (`NewTaskDraftScreen.swift:87`), 3 in Bots (`BotsTabView.swift:163`, folded only under 320pt) | 4 in Thread (`ThreadHeaderModel.kt:498`), 3 in New thread (`NewTaskDraftScreen.kt:241`), 3 in Bots (`BotsTabHeader.kt:53`), 3 in Bot Chat | Confirmed on both. Threads, Inbox, Library and Settings are within two |

### Item 8, root cause (observed)
`AIDataConsentStore` keeps an agreement under a provider key, and `aiDataRecipient` computes that key at each send from whatever has
loaded (`Features/AIDataConsent/AIDataRecipients.swift`, `AIDataConsentStore.swift`). A scratch test failed in three ways:

1. A thread that is not loaded asks about nobody, then asks again by name once it has loaded. Asked: `<unnamed>`, `Anthropic`.
2. An account id that is not mapped yet and its driver get two keys: `work`, then `anthropic`.
3. A computer name that arrives while the question is open makes a new question, because the gate compares display names too.

4. The thread's card names one provider while its composer is set to a model of another. Found while fixing the first case.

Which of these the reporter met is not known. The fix resolves the provider before it asks, for at most two seconds, by the same rule the
composer uses, and compares computers and provider keys only. If the computer does not answer in time, a second question is still possible. An agreement about an unknown provider must still not cover a named one (App Review 5.1.2(i), pinned by
`testAnAgreementIsKeptPerComputerAndProviderAndCanBeTakenBack`).

## Expanded audit, 2026-12-31 (PR 4 and later)
Five read-only subagents read the code of both apps. Nothing was run. "Confirmed" means the lead opened the cited code as well. The other
rows are the subagents' reading. Folders are relative to `Sources/Features` (iOS) and `si/goat/mobile/features` (Android).

### P0, typed text lost without a question
`goatKeepsUnsavedText` guards three iOS screens. Android has `rememberGoatFormSheet`.

| ID | Form | iOS | Android |
|---|---|---|---|
| S1 | New issue, Edit issue | defect, confirmed for New issue: `Issues/ForgeIssuesListView.swift:380`. `Issues/ForgeIssueEditSheet.swift:118` | ok |
| S2 | Bot name, purpose, instructions, tools | defect, confirmed for the member editor: `Bots/Chat/GoatBotMemberEditorSheet.swift:93`. `Settings/Bot/SettingsBotProfileSection.swift:149`, `SettingsBotToolsSection.swift:172`, `Bots/Tab/NewBotSheet.swift:93` | ok, tool list not checked |
| S3 | Edit message | defect, confirmed: `Threads/Detail/ThreadMessageBranchControls.swift:298` | ok |
| S4 | Code review comment | defect, confirmed: `DevTools/Diff/ThreadReviewCommentSheet.swift:518` | ok |
| S5 | Bot draft reply | defect, confirmed: `Bots/Chat/GoatBotDraftReplySheet.swift:78` | defect: `bots/proactive/BotProactiveUi.kt:220` |
| S6 | Terminal Compose | defect, confirmed: `DevTools/Terminal/TerminalControls.swift:221` | defect: `devtools/terminal/TerminalContextSheet.kt:230` |
| K7 | Issue comment, PR reply (Back) | defect: `Issues/ForgeIssueDetailView.swift:327`, `PRs/PullRequestReviewRouteScreens.swift:613` | defect: `issues/IssuesScreens.kt:393`, `prs/activity/PullRequestDiscussionScreen.kt:128` (NEEDS-DEVICE) |
| K8 | Create pull request | defect, confirmed: `Git/GitCreatePullRequestSheet.swift:44` | ok |
| N2 | Any form, when an app link opens | `Navigation/GoatNavigator.swift:185` asks only screens that registered, and only notes do | defect: `navigation/GoatNavigator.kt:103` never asks |

### P0, one double tap acts twice

| ID | Action | iOS | Android |
|---|---|---|---|
| F1 | Generate an image or video | defect, confirmed: `Media/Studio/MediaStudioViewModel.swift:454` | defect, confirmed: `media/studio/MediaStudioController.kt:380` |
| F2 | Fork from a reply | ok | defect, confirmed: `threads/detail/ThreadFeedController.kt:743` |
| F3 | New chat in Bot Chat | defect, confirmed: `Bots/Chat/GoatBotFullViewModel+Composer.swift:444` | ok |
| N1 | Add project | ok | defect, confirmed: `threads/newtask/NewTaskDestinations.kt:591` |

### P1
- **Navigation:** `push` accepts the route already on top, confirmed in `GoatNavigator.swift:151` and `GoatNavigator.kt:77` (N5). A second
  tap on Close can also close the page below (N6, NEEDS-DEVICE). Swipe back in a side chat and in a changed scheduled task on iOS 26 (N3,
  N4, NEEDS-DEVICE).
- **Sheets:** the webhook secret that is shown once goes away with a stray swipe (S11, both). The mask editor loses its strokes (S7, iOS). The
  Android warning about a key puts "Send anyway" where Cancel belongs (S10). New bot closes itself when the active computer changes (S12, iOS).
- **Feedback:** the Threads undo bar sits behind the Android dock at a fixed 80dp, constant confirmed at `ThreadsScreen.kt:702` (F4,
  NEEDS-DEVICE). Issues say "no comments" while they load (F7). New session can open two terminals (F5, Android, NEEDS-DEVICE).
- **Touch targets, iOS:** capsules drawn outside the button (T1), a 44pt frame outside the plain button (T2), bare text actions (T3), small icon
  buttons (T7), the connection pill (T9), the attachment X (T10).
- **Text:** English only strings in Android review, files and bot steps (T4, T5). Fixed font sizes that ignore Text size on iOS, about 300 by
  script, an upper bound (T6).
- **Keyboard:** the Search key does nothing in two Android searches (K10). Return adds a line to an issue title on Android (K11).

### P2
S14 to S25, K12 to K15, N7 to N13, F8 to F15 and T11 to T24: dialog labels and roles, detents, autofocus and Return in one-field dialogs, first
load empty states, ripple shapes, haptics, text under 12pt, TalkBack labels, fixed heights.

### Behavior decision
Tapping the selected tab again does nothing on both platforms. The comments say this follows the archived React Native app, and
`GoatNavigationTests.swift:176` pins it (N10).

### Order of work
Approved by the coordinator on 2026-12-31, because lost text and double sends cost people their work:
PR 1, PR 4 (unsaved text, webhook secret), PR 5 (double taps, duplicate pushes), PR 2, PR 3, then PR 6 (touch targets), PR 7 (Android
strings) and PR 8 (remaining P1 and P2). Each stays within the 500 line limit, so some will split. Scrolling to the top on a second tab tap
waits for the owner.

## Decisions
- PR 1: rules, item 8, item 3, item 5. PR 2: items 1, 2, 4, 9. PR 3: items 6, 7, 10.
- Android gets no consent sheet. Adding one is a product decision outside this work.
- The tap-outside helper only watches touches, as the chat feeds do today, so buttons, links and a Korean syllable in progress survive.
- `Usage*` files are not touched.
- Android closes the keyboard when a finger drags into it. `imeNestedScroll` also opens the keyboard at the end of a list, so it is not used.
- Item 6: centered title, close on the leading side, at most one action on the trailing side. Most iOS sheets already look so.

- PR 2, item 1: the dock field takes text in place and opens a page only to send or for its plus. The words stay in the dock, also through
  a restart, until the opened composer takes them. That composer sends them through its own path, so consent, key warnings, the queue and
  the default project of New thread (approved by the coordinator) all apply. Words are only filled in, never sent, when the composer
  already holds a draft, a quote or a file, when a GOAT approval is open, or when the screen is not ready within 10 seconds.
- PR 2, item 1: New terminal stays a button, because it takes no words.
- PR 2, item 2: Find takes only the place of the message bar. Open requests stay on the screen. A quote or an edited message closes Find.
- PR 2, item 9: a new chat uses the header row and the canvas of an open thread. On Android its canvas was white and the thread's was grey.

## Proofs
- Observed: `swift test --filter ScratchDoubleConsentTests`, 3 tests, 3 failures, on the baseline.
- PR 1, baseline `a7112752fe9`:
  - iOS: `swift test` without `Build26NewTaskListInboxTests` and the classes in `Tests/rust-list-tests.txt`: 4,441 XCTest and 440 Swift
    Testing tests passed. `testALinkInADecisionOpensItsThread` of the first class hangs in the macOS test process on the baseline too.
  - Android: `:app:testPreviewDebugUnitTest` with the UniFFI stub, as in CI: 4,596 unit tests (22 skipped) and 547 Compose tests, 0 failed.
    Bindings left in `native/goat-pen-rs/generated` by an iOS core build switch Gradle to the direct bindings, and then about 300 Compose
    tests fail because the library is missing. Set `GOAT_PEN_RS_BINDINGS_DIR` to a folder that does not exist to test as CI does.
  - `check-ratchets.ts`, `check-discipline.ts` and `check-native-mobile-ratchets.ts` pass.
  - Real taps on the iOS Simulator with a paired, seeded host: one consent question on the first send and none on the next send or in
    another thread of the same computer. App Connections search: the X clears and keeps the keyboard, then closes. A tap outside closes the keyboard.
  - NOT RUN: Android emulator (this Mac lacks the NDK that packaging needs), `goat2-client-core` tests (no Rust file changed).
  - Android Threads list with the Rust library, as in CI's second step: `:app:testPreviewDebugRustListUnitTest`, 698 tests, 0 failed.
  - Independent review of `c7a68260ac8` (another model): two P1. The new lookup could answer with the provider the saved thread had
    instead of the account just picked, or with a thread of another computer. Both now have a test that failed first. After loading, only
    the composer names the recipient, a lookup must name the destination computer, and the recipient is checked again after the answer.
  - Review of `1eb543d7a8e`: two more P1, both older than this change. A model picked while a photo was prepared, or while a card's message
    waited, got a message agreed for another one. The model is now fixed when the person agreed, and a test failed first for both paths.
    When the lookup timed out, the thread list's provider stood in, which can be the last one and not the next one. Now the question names
    nobody then. NOT RUN: a test of that timeout, because the test client has no live thread list.
  - Review of `21b8f8e1a82`: an agreement from when nobody could be named ended the search for a name (older than this change). The search
    now always runs, and the test failed first. Approving a plan reads the mode after the second question. Kept against the review: when
    the computer does not name the provider in time, the question says that messages go to the AI provider set up on that computer, and
    Agree sends the message. Holding it back would end sending to a thread that has not loaded, which is a product decision.
- `scripts/mobile-paired-e2e.ts` with the released host: after about ten minutes the scratch host updated itself, changed the shared
  install and restarted outside the script. Stop such a run early, and check that no scratch host is left.
- Design audit of `3b5da73317a`: two gaps against MOB-CRAFT-03, both fixed. On Android a button or row outside the field now acts and closes
  the keyboard (`ChatTouchKeyboardTest`, failed first), and chats, composers, the terminal and the remote browser keep their own rule through
  `ownsKeyboard()`, as on iOS. On iOS a tap beside a field on its row counts as outside, and the X is protected by itself.
- PR 4, sheets that lost typed text (S1 to S6, K8) and the webhook secret (S11):
  - iOS: the forms use `goatKeepsUnsavedText`. Cancel and Close ask when something changed, and a swipe does not close them. An untouched
    form closes at once. Android: the bot reply and Terminal Compose use `rememberGoatFormSheet`.
  - The webhook secret closes only with Done on both platforms.
  - `FormsAskBeforeClosingTest` failed first for Terminal Compose and the secret. K7 (Back) and N2 (app links) follow in their own PR.
  - Editing a sent message whose own words start with a `>` block, in a message with a quote, counted as changed when it opened. The test in
    `Build22ThreadDetailWiringTests` failed first. It needs the Rust core, so it is in `rust-list-tests.txt`.
  - Review of `982a362fa2b`: two P1 said that a tap outside an Android sheet skips the question and closes the secret. It does not: Material
    1.3.1 asks `confirmValueChange` before it hides a sheet, and `FormsAskBeforeClosingTest` now taps outside both. One P2 was right: the iOS issue
    editor compared with the issue as the page behind last loaded it, so a refresh could ask for nothing or save an old title over a newer
    one. It now compares with the issue it opened with, as Android does. NOT RUN: a test of that refresh.
  - Gradle's file watching missed an edit and gave back old results. The 547 and 4,585 Android tests below ran with `--no-watch-fs` and `--rerun`.
  - Tests on the branch with Batch #15: Android 547 Compose, 4,585 unit (22 skipped) and 712 Rust list tests, iOS 3,913 XCTest (13 skipped),
    440 Swift Testing and 755 Rust list tests, no failures. NOT RUN: `Build26NewTaskListInboxTests`, which hangs on this Mac on the base too.

## Open
- Notification replies, the Inbox and voice calls still take the provider from the thread list first (`ThreadAIProvider.find`), so they can
  name the last provider of a thread and not the next one. Messages in the phone's queue run with the thread's model of that moment.
- Review P2, for a later PR: the provider lookup does not follow a cancelled caller.
- PR 2, review P2: a draft for a relayed default computer changes its computer while it loads. The dock counts that as a change, so the words
  stay in the composer and the person sends them.
- PR 2, review P2: Android loads the saved drafts at app start. If Find were open before that read ends, a loaded draft would close it.
- PR 2, design audit P1 (iOS): a message from the Bots dock went to another chat when the person picked one while the first still loaded.
  Its chat is now the first one that opens, and any other choice ends the send. On both platforms the 10 seconds count from Send. A new
  thread counts from its own screen, because the person may look for the project a while.
- PR 2, design audit P1 (iOS): the dock emptied when the list of bots was empty or did not load, and nothing kept the words. The dock now
  keeps them until a chat stores them as its draft, which it does not do while a queued message is edited. The new thread screen has the
  same guard. Five tests in `Build31BotDraftTests` cover this, and four of them failed before the fix.
- PR 2, design audit P1 (Android): Back keeps the view model of a bot chat, so the chat can come back in the middle of an edit. A tab picked
  then took the words of the dock and sent them. The dock now pins the chat the screen opens with, as on iOS. Two tests in
  `Beta21BotsWiringTest` drive the real screen, and the one with the other tab failed before the fix.
- PR 2, review P1 (Android): a page that slides out is still composed and could take the next message of the dock. A screen now only takes
  the message that waited when it opened. The same words sent twice count as two messages, which the first version of the fix missed. The
  test failed before each of the two fixes.
- PR 2, design audit P1 (Android, and iOS found with it): another bot's chat, opened above the one the dock opened while that one still
  waited, took the message. On Android the message now carries the key of the page the dock opened. On iOS the dock opens the bot without
  naming it, and a page that names a bot or a computer leaves the message alone. The first version of the iOS check missed the computer.
- PR 2, design audit P1 (Android and iOS): a recipient picked before, without any words, counted as an empty box, so the message went to that
  bot. It now stays in the box beside the recipient, and the person sends it.
- PR 2, review P2 (Android), open: a chat that is already on screen beside the dock, as on a tablet, does not take a new message by itself.
  The words stay in the dock. A chat whose draft key changes during an edit ends the handover too, and the words stay there as well.
- PR 2, review P2: a new thread whose stored draft is missing leaves the words in the dock and does not ask again while it is open.
- Design audit P2, for a later PR: in Android Add project, switching GitHub publishing on while an ordinary add runs can start a second one
  (`NewTaskDestinations.kt`). Lock the switch meanwhile and share one guard between both ways to submit.

## PR 5, one double tap acts once (F1, F2, F3, N1, N5)
- Media Studio ignores the same request within a second while the first runs. Another prompt, or the same one later, still runs. Fork ignores a
  repeat for the same reply, New chat a second request while the first is open, and Add project turns its button off until the computer refuses.
- Opening the page that is already on top does nothing. Android `navigate` did this before, `push` and iOS did not. A new terminal opened from a new
  terminal has the same route, but no screen offers that: the sheet for it opens from the Threads list and the iPad shortcut skips it already.
- Review of `72ae06ab0eb`: approved, with three P2. The New chat guard is now for each computer and bot, and a clock set back no longer blocks a
  picture. Kept: another number of pictures for the same request within the same second is ignored.
- Every case has a test that failed first. The rule is `MOB-CRAFT-10`.
- From the design audit of PR 4: in a window 280dp high, Done in the Android webhook secret sheet was 9dp high, and it is the only way out. The sheet
  scrolls now. iOS also has Done in its header.
- Open: a second tap on Close can close the page below (N6), and two quick taps on New session on Android (F5). Both need a device.

## PR 3, one sheet header and two header controls (items 6, 7, 10)
- One header for each platform. iOS `GoatSheetHeader` serves the sheets without a navigation bar, and `GoatSheetCloseItem` puts the same close button
  in the ones with a bar. Android `GoatSheetHeader` serves all of them. The title is centered, close is on the leading side and one action may be on the
  trailing side. The older headers are deleted: four on iOS, and on Android the picker, Git, pull request and Connect apps ones.
- "Done" stays where it applies something, such as the mask of Media Studio. A sheet that only closes has the X.
- Bot Chat has one menu with New chat, Find and the closed chats. This also removes the second control that closed Find.
- Threads and new threads keep Terminal beside the menu, on phones and tablets. Files and Git are the first rows of the menu.
- Bots has the menu with Search and Connect apps, and New bot. When only one of the two is offered it stays a button. The mark for a needed sign-in
  is on the menu.
- Found by a scan of every header: the terminal had a third button for Close terminal, which its menu already had, and a file in an archive on
  Android had a third one for the source, which is now the same switch as in other files.
- Cost: Files, Git, Search and Connect apps need one tap more than before.
- Review of `91d88ba5d28`: approved, with two P2. The Android photo sheet and the sheet for secrets had no close button, and now have one. Android
  `GoatSheetHeader` has no default for close any more, so no sheet can leave it out by accident. In a very narrow split view a side chat could lose
  Finish, and now always keeps it.
- The Android menu in Bots says aloud that an app needs a sign-in, as on iOS.
- A live pass on the iOS Simulator with a paired scratch host found four sheets without a close button, which no scan of the code had shown: pairing (it
  had one only during an attempt), adding a private key, submitting a review and a new project folder. All have it now. Sheets that ask a question, such
  as consent, keep only their answers.
- The same pass fixed the blue icons in the thread menu and the oval button in Bot Chat.
- The first version of this entry said that the one header served all Android sheets. It did not. A later scan found twelve sheets on Android and six on
  iOS with a header of their own or none, and some titled sheets without a close button. All use the shared one now. Two forms on Android had Cancel, and
  now have the X. They still ask before typed words are thrown away.
- Kept as they are: the model picker, which is the same on both platforms and has its own first page, and the Android sheet that approves a pairing.
- A second live pass, after the merge of Batch #20, showed a blue X on the iOS pairing sheet. A search then found more sheets with a close button of their
  own. Agents, Background work and QR approval had it on the trailing side. They use the shared one now, and so do the project filter, the artifact sheets
  and the legal page. The pairing sheet keeps its own button, because it can also be Back, in the neutral color.
- Review of `c9b7a787bee`: approved. Three P3 for the next PR, all with the X on the leading side already: linked pull requests
  (`ThreadPullRequestsSheetView.swift`), the pull request filter search (`PullRequestFilterSearchView.swift`) and custom snooze
  (`ThreadsCustomSnoozeSheet.swift`) still draw their own header or X.
- Tests on `c9b7a787bee`, iOS: 3,849 XCTest (13 skipped), 440 Swift Testing and 820 that need the Rust library, no failures. Android on `1d1be92b0d6`, after
  which no Android file changed: 4,557 unit (22 skipped) and 745 that need the Rust library, no failures, and 557 Compose with 4 failures. Those four
  (`Beta22BotsAndNotesTest` three times, `LiveTF3AndroidGoatBotParityTest` once) fail on `goat2` at `24641117d78` too, since #8129.
- NOT RUN: `Build26NewTaskListInboxTests`, which hangs on this Mac on the base too, an Android emulator or device, and an iPad.
- Design audit of `2263599aac0`, one P1 (iOS): the X that this PR added to the new project folder sheet closed it while the computer still made the
  folder. The late answer then replaced the folder chosen since, for a clone target too. A swipe could do the same before this PR. Close and swipe are
  off now while the folder is made, and a late answer no longer moves the path. The new test in `Wave12CFolderBrowserViewModelTests` failed before the
  fix for both. The sheet that submits a review also turns Close off while it submits.
- Review of `55d03289834` by a Gemini model (the earlier reviewer hit its rate limit), one P1 (iOS): the X that this PR added to Start work of a note
  closed it while the work started. The late answer then closed the sheet open by then and went to the new thread. Android already blocked this. Close
  and swipe are off now while it starts, and a late answer opens nothing. A search of all sheets with a close button from this PR found no third one.
  From the same review, the new folder sheet now stays until the new path is ready, and a diff comment cannot be closed while it is sent. A disabled X
  looks disabled on iOS and in the Android pull request forms. The tests in `Build33IntegrationTests` and `Wave12CFolderBrowserViewModelTests` failed
  before the fix.

## PR 3 follow-up: sheets
Stacked on `b9a1be582fe`.
- **New folder (iOS):** the sheet closed itself on the first try after a path was typed, and stayed on the second. Reproduced on `b9a1be582fe` with a
  paired scratch host. The sheet was attached to the `Section`, so it belonged to rows that move when the keyboard closes. It is on the form now, for
  Local folder and Clone destination, and stayed open in three out of three tries.
- **Skills (iOS):** a search for the same shape found `SettingsSkillsSection`. Filtering and then tapping a skill closed its sheet in the same way,
  reproduced too. It is on the page now, for Agent behavior and for a computer's page. MOB-CRAFT-06 says where a sheet goes.
- Six sections carry an alert or a confirmation instead. None was reproduced, and none sits under a search field, so they are unchanged.
- **Diff comment (iOS):** swipe stays off while a comment is sent, also after its text is cleared (design audit P2 on `b9a1be582fe`).
- **Headers (iOS):** linked pull requests, pull request filter search and custom snooze use the shared close button or header. The header's action can be
  filled, for the check mark of custom snooze.
- **Add project (Android):** GitHub publishing cannot be switched on, or started, while an ordinary add runs (design audit P2 on PR 5). The new test in
  `Beta25NewTaskTest` failed before the fix.
- The sheet fixes have no automated test: the fault needs a real keyboard and presentation. The live runs are the proof.
- Review of `0cda3760a3` by a Gemini model, one P1 (iOS): the folder list has a third page, Project overview in Settings, which the first fix had missed.
  New folder did nothing there. It has the sheet now, and a live run on that page opened it over the keyboard. From the same review, two sheets on a
  single row below a text field moved to their page: New page in Memory, which stayed open live, and Choose photo in Edit profile. Neither was
  reproduced on the old code.
- Open, P2: the bot page in Settings keeps the sheets of Edit profile and of each tool list on their rows. Its text fields are further down, and the
  fault was not seen there. Also open, from the review: when the computer changes while New folder is open, its name is lost and a late answer goes
  to the computer chosen since, as before this work. New page in Memory still has Cancel and Create as text.
- Tests after the review: iOS 3,851 XCTest (13 skipped) and 440 Swift Testing, no failures. Android 4,558 unit (22 skipped), no failures, and 557
  Compose with the four failures that `goat2` has since #8129. Live on the iOS Simulator with a paired scratch host: New folder in Add project (a folder
  was made, and the path moved to it) and in Project overview, the skill sheet and New page. Custom snooze was only rendered headless.
- NOT RUN: the iOS tests that need the Rust library (no macOS build of it here, and no change near them), `Build26NewTaskListInboxTests`, an Android
  emulator, and a live look at linked pull requests, the filter search, the diff comment sheet and Choose photo.

## Touch targets on iOS: measured, no change
The expanded audit listed small touch targets on iOS as P1 (T1, T2, T3, T7, T9, T10). It had read the code and nothing was run. A temporary probe page on
the iOS Simulator (iOS 27.3), driven with real taps on `dc142678a6d`, does not support it:
- A 20pt high text button with no frame takes taps up to 26pt above and below its center, and misses at 30pt. So does one with a 44pt frame inside or
  outside. iOS adds this margin itself, so T1, T2, T3 and most of T7 already have more than 44pt.
- The margin is lost where something else takes the tap. A 22pt button on a tappable card misses at 16pt, and the card opens. With its content shape
  grown by 11pt it takes that tap.
- The places where that can happen were read one by one. The badges in a thread row, Retry on a pending draft and the clear buttons of search fields
  already have a larger shape or frame.
- The X on an attachment (T10) is small on purpose on both platforms. A 44pt one covered the center of the tile and removed a photo on a real device.
- A click test on macOS gave the opposite result for the same views. Hit testing for iOS has to be checked on iOS.
- Not checked: a finger on a real device, and the frames that VoiceOver and Voice Control use, which stay small for the plain text buttons.

## Android text that stayed English (T4, T5)
Stacked on `dc142678a6d`. Android only. The same words on iOS were not checked in this change.
- **Screen reader labels:** about 45 labels and states, such as "Expanded", "Sent at" and "Copy prompt", were English in every language. They are string
  resources in nine languages now. `Modifier.describedAs` takes the finished text, because a semantics block cannot read a resource.
- **Diff review:** a Korean render of the page showed English that the search for literals had missed: "Working tree", "Changed files (0/1 reviewed)",
  "LINE 2". The logic builds these sentences, so they use a `CopyTranslator` table (`l10n_diff_source`, 80 sentences), like pull requests. It covers
  the page, both menus, the comment sheet and its messages. What the agent reads in the draft stays English, and the new test in
  `Beta21DiffReviewP0AndFilesTest` checks both.
- "2줄" says "two lines". A line number is "2번째 줄", as on the pull request page. Japanese had the same fault in the comment button.
- Tests: 4,559 unit (22 skipped), no failures. 557 Compose with the four failures that `goat2` has since #8129. Both ran on the code after the
  review.
- Review of `b69acc7f3b` by another model, no P0/P1. Fixed from it: a work log row that cannot open had started to say "Collapsed" (P2, now checked in
  `Wave3BThreadFeedParityTest`, which fails without the fix). The banner of the diff page no longer matches short patterns against errors from the
  computer (P2). The summary of a work log row and the automation label were still English (P3). The zoom state of the image viewer was too.
- Round 2 on `8719b51147` approved. Two P3 fixed after it: the image viewer said "Hide controls" in English, and the Russian zoom label had one plural for
  every number.
- Deleted: `DiffScopeSegmentedBar` and `DiffReviewFilterDropdown`. Nothing called them.
- After an edit, a running Gradle daemon sometimes tested the old classes. `--no-watch-fs` avoids it.
- Two tests of `Beta21DiffReviewP0AndFilesTest` (`p1_22_…`, links in Markdown) fail when the class runs alone, on `dc142678a6d` too. They pass in the
  full suite.
- Open: the file browser, the photo picker, the key buttons of Live Voice and possibly the thread menu still have English. That is the next change.
- The translations were written by a model. No native speaker has read them.
- NOT RUN: TalkBack, an Android emulator or device.
## Android text that stayed English, part 2
Stacked on `34e1b2bd8fa`. Android only.
- The file browser, its search and previews, the photo picker and the key panel of Live Voice used English in every language. They share one
  `CopyTranslator` table now (`l10n_files_source`, 67 phrases, nine languages).
- Errors go through `message`, so only whole sentences of the app, and text that equals an entry of the table, are
  translated. Any other text of a computer stays as it came. "Workspace" is translated
  only for the root of the path, because a folder can have that name.
- A comment in the draft was signed "You" in every language (design audit P2 on `34e1b2bd8fa`). The name of a real reviewer is shown as it is.
- Review of `ad6ab78cf6` by another model, no P0/P1. Fixed from it: `CopyTranslator` turned a curly apostrophe in a search text or a name into a straight
  one, in every table. The reasons why a photo was not added and two buttons of the file preview were still English.
- The thread menu was on the open list by mistake. `ThreadHeaderText` already translates it.
- In Korean the connection already replaces an error of the computer with a general sentence, before this page gets it. That is unchanged.
- A Korean test searches file contents. A render of the file list, a file and the photo picker in Korean showed no English from the app.
- Tests: 4,560 unit (22 skipped), no failures. 557 Compose with the four known failures. Both ran after the fixes from the review.
- The translations were written by a model. No native speaker has read them.
- NOT RUN: TalkBack, an Android emulator or device. The key panel of Live Voice was not rendered in Korean.
## Comments that were lost on Back (K7), and audit follow-ups
Stacked on `b65223be92f`. The expanded audit listed this P0 and no pull request had fixed it.
- **Comment boxes, iOS and Android:** the comment on an issue and the reply in a pull request discussion were gone after Back. Each issue and discussion
  has one box now (`UnsentText`), and every page that shows it uses that box, so the words are there on the next visit, until the app ends. No question
  is asked. It also covers a link that replaces the page. The box is locked on every page while it sends. A posted comment is gone from all of them, and
  a failed one stays.
- Android ends a request with its page. Nobody knows then whether the comment arrived, so the words go. iOS lets the request finish.
- Android also saves the issue comment with the page, as before, for when the system ends the app. It saves nothing during a send. Open, as before
  this change: when the app crashes after a comment was posted, Android can restore a page it saved before, with those words in the box.
- Two reviews by another model blocked earlier versions (`89683e8408`, `b589fc32065`). Each page had its own copy of the words, so a comment posted
  from one page could come back on another. One shared box replaced the copies. The third
  (`c150d82c1b4`) found no P0 or P1. Two of its P2 are fixed: the issue page could stay busy after an error, and the box itself now refuses a second send. Declined: the words are not cleared when a computer is removed. Unsent
  thread messages are not either, and both are the person's own words on their own phone.
- **Android:** the error in the New folder dialog is translated (design audit P2 on `b65223be92f`).
- **Android:** the audit's other P2 was in `PhotoAttachmentDraftStrip`. Nothing called it, so it is deleted with its tile and two strings.
- Tests on both platforms cover two open pages, a failed send and the lock. Android also covers a cancelled send, a second
  send at the same time and what is saved, on the box and without a real page. NOT RUN: a
  simulator, an emulator or a device, rotation, and a Korean syllable in progress when the box locks.
- Left for the next change: an app link that opens over a form closed it without a question (N2).

## A link over a form with unsaved words (N2), and audit follow-ups

On `goat2` at `bccea66027f`. This was the last P0 of the expanded audit.

- A link that opens a page while a form holds unsaved words now waits, and the form asks its usual question. "Keep editing" drops the link. "Discard
  changes" closes the form and opens the link once. A form without changes does not ask.
- **iOS:** every form with `goatKeepsUnsavedText` tells the navigator that it is on screen. `aboveLocalSheets` asks the top one with unsaved words. The
  link opens when the form is gone, so a form that is saved while the question is open lets it through too.
- **Android:** `rememberDiscardGuard` does the same through `KeepUnsavedForm`, and `GoatNavigator.open` asks. With two forms open, the one below is asked
  after the one on top.
- Content shared into the app asks as well. After "Keep editing" it stays in its inbox and opens when the form is gone. So do the thread button of a live
  call and, on iOS, the one in the alert about a refused approval.
- Review of `9e140fee21` by another model blocked it: a share on iOS still replaced a form without a question. Android did the same. Two P2 from it
  are fixed: on iOS a comment that is being sent ignores "Discard changes", and the link waited on and could open much later. On Android the memory page
  could open a file the person had decided against.
- Review of `7d82725384` blocked it again: three iOS forms that stay open while they send or save did not say so, and "Discard changes" left their text
  without protection. All five forms that can be busy pass `isBusy` now. The other callers always close.
- Review of `f3aac416bc` approved. One P2 was worse than that and is fixed: on iOS a share that waited for a form was marked as dismissed when the form
  closed, and never opened. The inbox remembers it now, and asks once. Open, as before: with two iPad windows a share can open in both.
- The design audit of `550b1136e7` found that only iOS kept a busy form. On Android a link closed a form in the middle of a save, or left it while it was
  sending without changes. `GoatDiscardGuard` knows `isBusy` now: the form stays, and "Discard" drops the link. All Android forms that save or send pass
  it, and so do seven more iOS forms. Their Cancel waits for the save as well, except in the commit form, which closes while the commit goes on. A test covers it and fails without the change.
- On Android the memory page counted as a form even with no file open, so shared content waited until the person left the page. Fixed.
- A difference that stays: when a form finishes its save while the question is open, iOS then opens the link. Android drops it. Shared content opens on both.
- Review of `4ac64ba16d` blocked it: the report sheet on Android and the commit and terminal forms on iOS still did not say that they were sending.
  After this every caller of both helpers was read. The ones without `isBusy` save at once.
- Forms with a question of their own were left for the next change, below.
- Audit notes on `793a1d1e9ce`: the saved issue comment on Android has its issue as a key, `UnsentText.send` on iOS refuses a second send by itself, and
  the reply button on iOS shows that a reply is being sent from another page.
- Observed on the iOS simulator, paired to a seeded Dev host, with a thread link over the New bot form: the question appears and the name stays, Keep
  editing drops the link, a link over the photo picker of the form closes the picker and asks, Discard opens the thread once, and an untouched form does
  not ask.
- Tests: Android 4,573 unit (22 skipped) and 557 Compose, iOS 3,851 XCTest (13 skipped) and 440 Swift Testing, no failures. The four Compose tests that
  failed before pass since Batch #23.
- NOT RUN: an Android emulator or device (this Mac has no NDK for the Rust library), a real share from another app and a live call on iOS.

## Forms with a question of their own

Stacked on `8a389ed91c`. These forms asked before they closed with a dialog of their own, so a link did not wait for it and their text was lost.

- **iOS:** the memory file editor, the older memory editor, the artifact text, the board plan and the scheduled task use `goatKeepsUnsavedText` now.
- **Android:** the board plan and the scheduled task use `rememberDiscardGuard`. The artifact text keeps its draft between visits, so it did not need it.
- The old dialogs are deleted with their texts. The board plan and the artifact text now show the same words as every other form.
- **Android notes** use `rememberDiscardGuard` too. Words are saved 1.5 s after the last key, and a link that came sooner lost them. Found in review.
- Not changed, because they keep the words by themselves: notes on iOS, which save them before the page goes, and the file editor on iOS.
- **iOS, scheduled task:** the list of conversations opens as a menu, like the two pickers beside it. It was a page of its own, so the task was off
  screen and not registered while it was open, and a link did not ask. Found in review.
- Known limit (Android): turning the phone while the question of a note is open closes the question and drops the link. The words stay.
- Design audit of `8bfded8a92`, two P1 and one P2, all fixed:
  - Android notes stay while they are saving, whatever the answer is. A link cancelled the write. When it had already reached the computer, it would
    be sent again and conflict with the same words.
  - iOS scheduled task: the notice about saving and the question share one value. Each one clears only its own now.
  - Android scheduled task: one dialog at a time.
- **iOS, every form:** when another alert takes the place of the question, the link is dropped. Found on the simulator. A save failed while the question
  was open, and leaving the form later with Back and Discard opened the thread of the old link.
- Observed on the iOS simulator, paired to a seeded Dev host that was paused to keep a save running: a link over the notice about saving asks, and after
  the save fails, Back and Discard go back to Settings. A link over the open list of conversations asks. Discard opens the thread.
- Known limit (Android): a note that is saving asks even when its words are already stored on the phone, and drops the link.
- Tests, Android: 4,575 unit (22 skipped) and 557 Compose, no failures. `A8NotesRestoreTest` runs in `contactSheetPreviewDebug`, not in those two, and
  passes. The tests of the saving note and of the one dialog fail without
  their changes.
- Tests, iOS: 3,851 XCTest (13 skipped) and 440 Swift Testing, no failures, without the tests in `rust-list-tests.txt` and
  `Build26NewTaskListInboxTests`, which hangs on this Mac.
- NOT RUN: the tests that need the Rust library, and an Android emulator or device (this Mac has no NDK for that library).

## Remaining P1 (S7, S10, S12, F7, K10, K11)
On `75ecd7e975`, where #8271 and #8298 have landed.

- **Mask editor, iOS (S7):** Cancel and a link ask before painted strokes are lost, and a swipe does not close it. After Done it takes no more strokes,
  as on Android. They were not in the upload, and a review found that they were lost.
- **New bot, iOS (S12):** the sheet stays when the active computer changes and it has words or a picture in it, or is being sent. It names its computer.
  Its list of computers did not follow the phone at first. See the next section.
- **Issue comments (F7):** "No comments yet" shows once the computer has answered. Android said it while comments loaded. Both said it after a failed
  load. iOS shows an issue together with its comments, so the audit was wrong about its loading.
- **Warning about a key, Android (S10):** Cancel is a button of its own, and "Send anyway" no longer stands in its place. Three copies in English and
  Korean are one dialog in nine languages. iOS has no such warning.
- **Search key, Android (K10):** it closes the keyboard in the task search of a bot and in the model picker. Both filter while typing.
- **Issue title, Android (K11):** the edit form keeps it on one line, as the new issue form does.
- Already fixed on `goat2`: the GitHub switch in Add project is locked while an add runs.
- Open, they need a device: N3, N4, N6, F4, F5. T6 (fixed font sizes on iOS) is a project of its own.
- Observed on the iOS simulator, with the real mask editor on a temporary page, a sample picture and an upload held for 14 seconds: Cancel asks, Keep
  editing keeps the strokes, a swipe down does not close it, Discard does. A stroke during the upload is not taken, and the sheet closes when it is done.
- Tests, Android: 4,587 unit (22 skipped) and 557 Compose, no failures. The issue test fails without its change. Finding a key needs the Rust library,
  so the warning is tested by itself.
- Tests, iOS: 440 Swift Testing tests passed. Of 3,862 XCTest tests (13 skipped) two failed, `testARequestHasTheFieldsOfTheHelloOrTheCursor` and
  `testAReconnectRaisesTheHeldMachineAgainOnTheNewSocket`. Both fail on `75ecd7e975` without this change, and passed on `99f0429743`.
- NOT RUN: the tests that need the Rust library, an Android emulator or device, and a test of the Search key.

## One-field dialogs (K12, K13) and the review of #8320
Stacked on `7c5fc1987cb` (#8320), which has not landed yet.

- **Android:** nine dialogs that ask for one thing share `GoatDialogField`: go to line, new folder, link a pull request (two), name a saved view, save a
  plan, name a group, rename a thread, and the new task prompt. The cursor is in the field when the dialog opens, after the words that are there. Done
  on the keyboard does what the confirm button does, and nothing while that button is off.
- **iOS:** New folder and New memory page open with the cursor in the field. Renaming an artifact does too, its Return key saves, and VoiceOver names the
  field. The same dialogs that are alerts on iOS already had the cursor.
- **New bot, iOS:** the list of computers follows the phone while the sheet is open. If the chosen one goes away, the words stay, the sheet says so and
  Create is off until it is back.
- **Issue comments, iOS:** a refresh that fails no longer leaves "No comments yet" from before. A page that arrives afterwards counts as an answer.
- **Mask editor, iOS:** a finger that goes down during an upload draws nothing until it is lifted, also when the upload fails.
- Left alone: the provider account editor, which has its own Done and several controls, and searches, which have other rules.
- Tests, Android: 4,589 unit (22 skipped) and 557 Compose, no failures. Tests, iOS: of 3,863 XCTest tests (13 skipped) the same two fail as on
  `75ecd7e975`. #8317 is about those.
- Review of `ee1c40528a` by another model approved it. Fixed from it in New bot: the picker stayed off when one other computer was left, a refresh after a
  send could undo the move to a new Hub, and the list did not follow a changed name or permission.
- Review of `c1a67ede82` approved it. Open from both, P2, all in New bot: a sheet that opened while the Hub was away keeps that notice when the Hub is back,
  and the person picks the Hub from the list. A chosen computer that is renamed keeps its old name on the sheet. A change of the Hub that does not reach
  the workspace is seen at the next one, and a late old list could still undo a move to a new Hub.
- Observed on the iOS simulator with a paired scratch host: New folder and New page open with the cursor and the keyboard, and Done on a typed page name
  opens its editor. With the host frozen, New bot keeps the typed name, says that the computer is offline and turns Create off.
- NOT RUN: the iOS tests that need the Rust library, an Android emulator or device, a test of the mask gesture, and renaming an artifact in the app.
  Create coming back with the computer is only in a unit test: the phone did not reconnect to the thawed host while it was watched.

## Sheet heights and empty history (part of S14 to S25 and F8 to F15)
Stacked on `2bbaabc570` (#8323). Read file by file: the iOS sheets with one height, the texts that say "none yet" on both platforms, and the Android
dialogs with a text field.

- **One height, iOS:** the sheets for a link in a note and for a deployment review had a fixed height and did not scroll, so large text or an error could
  be cut off. They scroll and can be pulled up. Session status, forgetting a memory file, renaming a chat and the two review comment sheets can be pulled
  up too. The snooze sheet keeps its height, because it is measured and scrolls.
- **Renaming a bot chat, both:** missed in the section above. It starts with the cursor and Done saves. iOS could try to save an empty name, and the sheet
  could be swiped away or edited while it saved.
- **Link in a note, iOS:** the cursor is in the first empty field. Next goes to the address, and Done inserts the link.
  An address that is still only "https://" cannot be inserted.
- **Memory history, both:** a filter that hides everything says "No results". On Android nothing is claimed before the first answer or after a failed load.
  Another filter clears the list at once, so a failed load no longer leaves the runs of the filter before. It loads again when the computer is back. iOS
  reads the history with the whole page, so it has no such state.
- **Notes, iOS:** "No notes yet" showed for a hub that is offline and after a failed load. It now needs an answer of the hub, as on Android. Found on the
  simulator.
- **Account ID, Android:** its two buttons are 48dp. They were 36dp.
- Left alone: raising the budget of a cloud agent, where Done on the keyboard should not agree to spend money.
- Checked and fine: the other "none yet" texts that were read, and Android has no text set under 12sp.
- Review of `980c7f7283` by another model approved it. Fixed from it: a spinner on iOS that could never show, the runs of the filter before, the missing
  reload after a reconnect, and the rename sheet while it saves.
- Review of `0b15f55d90` approved it. Fixed from it, Android: a late answer for the filter before could fill the list of the new one.
- Observed on the iOS simulator with a paired scratch host: a filter without runs says "No results", renaming a chat starts with the cursor and Done saves
  it, and an offline hub only says that it is offline. The link sheet was opened from a temporary page that is not in this change, because the scratch
  host has no Notes.
- Tests, Android: 4,590 unit (22 skipped) and 557 Compose, no failures. Tests, iOS: of 3,864 XCTest tests (13 skipped) the two known ones of #8317 failed.
  An earlier run also lost `testThePageTalksWebRTCWithTheSystemWebView` to a timeout under heavy load. It passed five times of five alone.
- Found on the way, not touched: `Beta15InboxLibraryProvidersP0Test.p0_s5_02` fails when its class runs alone, and passes in the whole suite.
- NOT RUN: the deployment review sheet and the sheets that only got a second height in the app, the iOS tests that need the Rust library, and an Android
  emulator or device.

## Pressed thread rows and rows that cut off large text
Stacked on `33bde6a1a7` (#8325).

- **Thread and draft rows, iOS:** a tap showed nothing until the thread opened. The row now lights up. It holds buttons of its own, so it is not a
  `Button`, which would take them over.
- Measured in the list on the simulator: a quick tap is reported as pressed and released within about 2 ms, a longer one as pressed after about 150 ms, and a
  fast scroll also as a short press. The release can come before or after the tap. So the tap itself shows the highlight for 300 ms. A resting finger
  shows it 60 ms after the list reports the press, so about 210 ms after the touch. A release without a tap takes it away at once.
- Two versions before this one were wrong, and only a screen recording showed it. The first never showed on a tap. The second also flashed on a scroll.
- **Command palette rows and file tiles in the composer, Android:** they had a fixed height of 50dp and 72dp, so two lines of large text were cut off.
  These are minimum heights now. The palette row also has 3dp above and below its text. At the normal text size both keep their height.
- Checked and fine: most iOS text sizes under 12pt are glyphs, and the live voice buttons on Android have descriptions.
- Review of `b1fdef9c38` by another model approved it. Fixed from it: a release after the tap took the highlight away early.
- Review of `5f4cc6b700` approved it. Fixed from it: two sentences in this section. Open from it, P2: the new test checks that the row and the tile grow, and not
  that both lines fit.
- Open, P3: the 72dp picture and video tiles in the Android composer can still cut off large text.
- Observed on the iOS simulator with a paired scratch host, in Light and Dark: taps of 80 and 350 ms light the row up, and scrolls do not. On the version
  before the last fix, the swipe actions and the menu of a held row also worked.
- Tests, Android: 4,590 unit (22 skipped) and 558 Compose, no failures. The new test fails without the change. Tests, iOS, on `b1fdef9c38`: of 3,864
  XCTest tests (13 skipped) the two known ones of #8317 failed.
- NOT RUN: an automatic test of the press on iOS, VoiceOver, an iPad, the iOS tests that need the Rust library, and an Android emulator or device.

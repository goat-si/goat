# 2026-12-29 — Full 1:1 iOS <-> Android Mobile Feature, UX & Localization Parity Sweep

- **Base SHA:** `2123945b075ace082fb868b45d768a415a0eab23` (`origin/goat2`)
- **Work class:** C3 (Full 1:1 iOS <-> Android parity sweep across Threads, Composer/Model Picker, Side-Chat/New Task, Bots, Pull Requests & Localization)
- **Zero-conflict exclusion verification:** `EXCLUSIONS_CLEAN` (`+0L` in `crates/goat2-host-core/src`, `Pairing/`, `Settings/`, `crates/goat2-mobile-transport/`, `adaptive/`, `packages/goat2-client`, `crates/goat2-client-core`, and all sibling lidge Android lane files).

## Phase P — Audited & Resolved Parity Matrix

| ID | Domain | Sev | Dir | Parity Fix Summary & Files |
|---|---|---|---|---|
| **A3-01** | New Task | **P0** | iOS -> Android | Removed duplicate stacked `RuntimeChoice` shield dropdown below `PickerEffortStage` in `apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/newtask/NewTaskThreadSettingsScreen.kt` |
| **A4-1** | Bots / Security | **P0** | iOS -> Android | Added `ComposerSecretScanner.redactDetected(...)` (`ComposerSecretScanner.kt`), wired send confirmation ("Hide key" / "Send anyway") in `GoatBotComposerBar.kt`, and blocked secret-bearing GenUI/Visual follow-ups in `GoatBotDestinations.kt` |
| **A1-1** | Approvals / Security | **P0** | Android -> iOS | Added `blockedLine` and `isArgumentsCut` detection in `apps/mobile-ios/Sources/Features/Threads/Detail/ThreadCodeCellApproval.swift` and surfaced truncated-arguments warning beside actions in `ThreadPendingRequestsView.swift` |
| **A1-2** | Threads / Security | **P0** | iOS -> Android | Added inline secret-key warning + one-tap "Hide key" strip on custom Question answers (`ThreadPendingQuestionCard.kt`) and Branch Edit drafts (`ThreadBranchEditSheet.kt`) |
| **A2-01 / A2-09** | Model Picker | **P1** | iOS -> Android | Fixed Stage 2 `ModelPickerState.kt` so favorited legacy models stay visible in Favorites, search finds legacy models, and starred models float to the top (`favoritesFirst`); added active Speed highlight circle, non-default Options deviation dot, and fixed duplicate speed label in `ModelPickerControls.kt` |
| **A2-02** | Model Picker | **P1** | iOS -> Android | Aligned `ComposerRuntimeMode.PICKER_ORDER` (`ComposerOptionSelection.kt`) to canonical iOS order (`Supervised -> Auto-accept edits -> Auto -> Full access`) and rendered 2-line `detail()` descriptions in `ModelPickerControls.kt` |
| **A2-03 / A2-10** | Composer Triggers | **P1** | iOS -> Android | Stopped leaking `/plan` & `/default` in `ThreadComposerTriggerCoordinator.kt`; deduplicated provider slash commands case-insensitively and excluded visible-skill collisions in `ComposerTriggerMenuLogic.kt`; inserted Markdown `[#N](url)` for live PR suggestions with dedup support in `ThreadViewModelHelpers.kt` |
| **A2-04 / A2-05 / A2-06** | Composer | **P1** | iOS -> Android | Wired Steer vs Queue icon & a11y label (`ComposerSendChoice.kt`, `ThreadComposerComponents.kt`), proactive tappable unavailable-model banner opening model settings (`ThreadComposerSection.kt`), and live persistence key refresh in `ComposerAttachmentMenu.kt` |
| **A2-07** | Mentions / Korean | **P1** | Bidirectional | Added Korean `@` capability aliases (`컴퓨터`, `브라우저`, `폰`, `휴대폰`) in Android `ComposerMentionPopover.kt` and iOS `NewTaskComposerTriggerMenus.swift` |
| **A2-12** | Composer Rail | **P2** | Android -> iOS | Preserved active Fast/Ultrafast `⚡` and Persistent `∞` indicators in compact 1-row `ComposerRailPhraseView.swift` |
| **A3-04 / A3-05** | New Task | **P1** | iOS -> Android | Wired offline `MoveToInbox` send icon in `NewTaskDraftComposer.kt` and made unavailable-model block notice tappable to open model settings in `NewTaskDraftScreen.kt` |
| **A3-07 / A3-08** | Side-Chat | **P2** | Bidirectional | Separated `ThreadSideChatAvailability.canStart` from local manage in iOS `ThreadStatusLineView.swift`; fixed Android `ThreadSideChatsLine.kt` TalkBack label when archived side chats exist and `ThreadRouteHeader.kt` overflow menu visibility |
| **A1-7 / A1-9** | Threads List | **P1** | iOS -> Android | Added remote thread `Mark unread` & `Fork` actions in `ThreadsRowActions.kt`; added unselected `WORKING`/`WAITING` card recession (`0.55f` alpha + regular title weight) in `ThreadsComponents.kt` |
| **A1-11** | Inline Diff | **P1** | iOS -> Android | Added `onOpenFullDiff` clickable path + "Open full diff" action on truncated diffs and localized loading/retry/copy/truncation strings in `FileChangeInlineDiffView.kt` |
| **A1-12** | Board | **P1** | iOS -> Android | Exposed `Urgent` toggle in `ThreadBoardSteer.kt`, `ThreadBoardModels.kt`, and `ThreadBoardViewModel.kt` wired to `BoardPostInput.urgent` |
| **A1-14** | Find | **P2** | iOS -> Android | Replaced backtracking markdown image/link regexes with O(N) linear scan `stripMarkdownLinksLinear` in `ConversationFindModels.kt` |
| **A1-17 / A1-18** | Plan / Question | **P2** | Android -> iOS | Added long-plan collapse/expand (`>900` chars or `>20` lines) in `ThreadProposedPlanCardView.swift` and Markdown prompt rendering in `ThreadPendingQuestionCard.swift` |
| **A4-2** | Bots Tab | **P1** | iOS -> Android | Localized Hidden Bots fold (`숨긴 봇 (N)` / `펼쳐짐` / `접힘`) in `BotsRosterContent.kt` and auto-expanded hidden bots during active search in `BotsScreen.kt` |
| **A5-1** | Pull Requests | **P1** | iOS -> Android | Wired interactive per-file Viewed checkbox (`toggleViewed`) in `PullRequestFilesRows.kt`, `PullRequestFilesSection.kt`, and `PullRequestFilesSheet.kt` |
| **A5-2** | Pull Requests | **P1** | iOS -> Android | Routed Overview check row taps to existing in-app `PullRequestForgePage.CHECK_LOG` viewer via `PullRequestDetailScreen.kt`, `PullRequestOverviewTab.kt`, and `PullRequestStatusAndMergeSections.kt` |
| **A5-4** | Pull Requests Diff | **P1** | Android -> iOS | Ported `ReviewWordDiff.swift` and wired paired intraline word-level diff highlights into `PRInlineReviewDiffRows.swift` and `PRInlineReviewDiffContent.swift` |
| **A5-5** | Pull Requests Checks | **P1** | Android -> iOS | Fixed `ForgeText.rerunAll.string(locale)` locale bug and surfaced `Re-run failed checks` (`PullRequestExtendedL10n.rerunFailed`) in `PullRequestChecksRow.swift`, `PullRequestOverviewContentView.swift`, and `PullRequestForgeActions.swift` |
| **A6-L1 / L2 / L3** | Localization | **P1** | Bidirectional | Localized hardcoded English UI strings in Android (`GoatBotActivitySteps.kt`, `GoatBotHomePeekAndSuggested.kt`, `ThreadAutomationMessageRow.kt`, `ThreadWorkLogComponents.kt`, `ThreadPullRequestsSheet.kt`, `ThreadExtendedControlsUi.kt`, `FileChangeInlineDiffView.kt`, `BotsRosterContent.kt`); added 5 missing 9-locale keys to `apps/mobile-ios/Resources/Localizable.xcstrings`; aligned Korean labels in `values-ko/strings_b25_a3.xml` (`답장`->`답글`, `코멘트 남김`->`댓글 남김`, `컨텍스트`->`맥락`, `충돌 해결하기`->`충돌 해결`) and `values-ko/threads_strings.xml` (`threads_section_snoozed`->`스누즈됨`) |

## Verification & Proof Gates

- **RED -> GREEN (iOS):** `IosAndroidParitySweepTests` failed before fixes -> **6/6 passed** after fixes (`swift test --filter "IosAndroidParitySweepTests|ComposerRail|NewTaskComposerTrigger|PullRequestChecks|PRInlineReview|ThreadProposedPlan|ThreadCodeCell|ThreadStatusLine"`: **25/25 passed, 0 failures**).
- **RED -> GREEN (Android):** `IosAndroidParitySweepUnitTest` **6/6 failed** before fixes -> **8/8 passed** after fixes; broad regression run (`IosAndroidParitySweepUnitTest`, `IosAndroidParitySweepRenderTest`, `Beta19ComposerQueueOutboxTest`, `Beta19ComposerTriggersW5ATest`, `Beta19NewTaskBotMenusW5BTest`, `Beta17FileChangeInlineDiffTest`, `Beta21PullRequestsParityTest`, `Beta15PrBoardBotParityTest`, `A8LocalizationCompletenessTest`): **97/97 passed, 0 failures**.
- **Visual Renders (Light + Dark, BEFORE & AFTER):**
  - Android Robolectric (`ko-rKR`, Light + Dark): verified Speed active highlight circle, Options deviation dot, deduplicated footer (`⚡ 빠름 ⌄  옵션 ⌄`), Korean inline diff truncation + `전체 diff 열기`, and interactive PR file Viewed checkbox.
  - iOS SwiftUI (`ko`, Light + Dark): verified compact composer rail retaining `⚡` + `∞`, localized `모든 검사 다시 실행`, and newly surfaced `실패한 검사 다시 실행`.
- **Static Gates:**
  - `pnpm check:parity`: **0 finding(s)**
  - `pnpm check:ratchets`: **ALL PASS** (`ios-swift-file-lines-over-800: 0/0`, `android-kotlin-file-lines-over-800: 0/0`, `android-prod-java-util-base64: 0/0`, `android-prod-reflection: 0/0`)
  - `node scripts/check-discipline.ts origin/goat2 HEAD`: **0 finding(s)**
- **Independent Visual Parity + Code C-Gate (`thr_b42d129c0f26de8d8cf448cbf50d25d4`, `gemini-4-neon` high):**
  - Round 1: `CHANGES_REQUESTED` (5 P1s: `Localizable.xcstrings` full-file reformat churn, Swift CRLF `dropLast(2)` grapheme bug in `ReviewWordDiff.swift`, `[a](` $O(N^2)$ edge case in `ConversationFindModels.kt`, active secret confirmation gates on Android Question/Branch/Dictation sends, and production wiring of `onOpenFullDiff` in `ThreadWorkLogRows.kt`).
  - Round 2: **`PASS`** after fixing all 5 P1s and re-running Android (97/97 GREEN), iOS (25/25 GREEN), `pnpm check:parity`, `pnpm check:ratchets`, and `check-discipline.ts`.
- **NOT RUN:** Live simulator/emulator paired E2E (`scripts/mobile-paired-e2e.ts`) and full Android/iOS Release archive builds (verified via headless Robolectric + SwiftUI `NSHostingView` Light/Dark PNGs and unit/regression test suites per fast mobile iteration loop).

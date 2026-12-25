# iOS Build 32, lane 1: Korean and nine-language text, VoiceOver

## Goal

Build 30 live check, findings P2-11, P3-1, P3-5, P3-6 and P3-8. The surfaces below read in all nine languages of the app, and
VoiceOver does not reach the chat while the Live Voice notice or call covers it. The audit file itself is not in the repository, so
the findings come from the lane brief.

## Baseline

`pr/ios-native-tf31-build31` at `d5cc3eefae`. Observed there: build with 0 warnings, 6,763 XCTest (92 skipped) and 904 Swift Testing
tests without a failure, without the three link tests of `Build26NewTaskListInboxTests` that wait for a mouse-up on macOS.

## Changed

Paths are under `apps/mobile-ios/Sources`.

| Finding | Where |
|---|---|
| Work log folds, group summaries, row labels, durations, inline diff | `Features/Threads/Detail/ThreadWorkLogL10n.swift` (new), `ThreadWorkLogGrouping`, `ThreadWorkLogSummary`, `ThreadFeedActivityWording`, `ThreadInlineDiffView` |
| Permission modes, effort, speed and option names | `Features/Threads/GoatCoreComposerOptionModels.swift`, `Features/Threads/Detail/ComposerPickerL10n.swift` |
| Setup checklist, computer page | `Features/Settings/SettingsChecklistModel.swift`, `Features/Settings/Machines/` |
| `/` and `@` menus, their empty states | `Features/Threads/Agents/ComposerTriggerRanking.swift`, `Features/Threads/Detail/ComposerSlashCommandCatalog.swift`, `ComposerMentionSource.swift`, `Features/Threads/NewTask/NewTaskComposerTriggerMenus.swift` |
| Pull request errors | `Features/PRs/PullRequestErrorText.swift` (new) |
| Detached HEAD, default bot name | `Features/Git/GitL10n.swift`, `Features/Bots/Tab/BotsState.swift` |
| VoiceOver names | `SettingsAppearancePage`, `ThreadLiveVoiceEntryView`, `ComposerTriggerMenuView`, `WorkspacePadShell` |
| Reach of VoiceOver under a call | `Features/Voice/VoiceOverlayCover.swift` (new), `VoiceOverlayWindow.swift`, `LiveVoiceRootOverlayModifier.swift` |

The catalog has 355 new entries (3,930 to 4,285). No key is gone and no value of an existing entry changed.

## Decisions

- **Host text is translated where it is drawn.** The picker compares effort and speed names in English and sends ids, so only a fixed
  set of names is translated at the point of display. A name outside the set, a command, and an agent's own title stay as they came.
- **Feed rows are cached with the language.** The rows carry translated text, and the cache did not know the language.
- **The live row and the reasons for a missing output or diff are translated where they are drawn.** The feed tells the live row's
  states apart by the English words, and the reasons sit in caches that outlive a change of language.
- **Errors keep their English.** Bot send failures and offline checks sort errors by their words. Pull request screens translate a fixed
  set of sentences when they show them. Text of the provider stays as sent.
- **Outside English, summary phrases are joined with commas.** German keeps the capital of each phrase, which may start with a noun.
- **"Open full diff" without a path.** The button's VoiceOver name was "Open full diff for file" there. It now matches its visible title.
- **The default bot name is saved on the computer** in the language of the app at the time, like a typed name.
- **One reader for Computer Use.** Two copies of the same parser became one, with the same results in English.
- **Two windows need more than a modal trait.** On iOS the call is presented from a window above the app's window, so the trait on the
  cover does not hide the app. The app's window is taken out of reach while the notice or call covers it and gets its own value back
  when the call is minimized or ends, the scene changes or the view goes away. A window that was already hidden is left alone.

## Process

Plan audit by `gpt-6.1-terra` at xhigh: 2 High and 3 Medium findings, all taken into the plan before the build (the feed cache, the
restoring of the window, the saved bot name, error sorting, more users of the shared error helper). No architect consultation ran:
the work follows an existing pattern.

Code review round 1 by `claude-opus-5-6` at high on `4dd01bb3a0`: 0 P0, 1 P1 (the live "Thinking" row was still English), 3 P2 and
4 P3. All are fixed except the changed VoiceOver name above, which stays on purpose. Round 2 on 37fe1cbb12: GO, 0 P0 and 0 P1, 3 P3 (devlog formatting, no test of the drawn rows, two Korean
forms of "starting"). All three are fixed after the review, in tests, one Korean value and this file.

## Proofs

- New tests before the change: 18 of 18 failed. The appearance page test failed for a wrong reason (an empty tree) and was rewritten.
- VoiceOver's reach on real iOS windows: `Build32VoiceOverWindowTests` and `testPillsStayAboveSheetsAndLetOtherTouchesThrough` pass on
  the shared iPhone simulator inside a scratch host app. Without the cover call both fail, and without the calls on detach and teardown
  the first one fails. In the package's own runner both are skipped, because it has no window scene.
- Drawn rows: `testTheRowsDrawTheirEnglishStatesInKorean` fails when the three translation calls in the views are taken out.
- Final code: `swift build --build-tests` with 0 warnings. `swift test` with 6,791 XCTest (92 skipped) and 904 Swift Testing tests, 0
  failures, without the three link tests named under Baseline.
- Two earlier full runs were not clean. The first had 1 failure (`testStalledBotHydrationRPCDoesNotBlockWorkspaceSnapshotBeyondGraceWindow`).
  The second, at a load above 100, had 3 (`testALocalPictureIsReadOffTheMainThreadAndKept`, `testTimeGrowsWithTheTextOnly`,
  `testBug4_EnqueueBotHydrationPrioritizesActiveMachineFirstBehindCap3Queue`). None covers code of this lane. The first passed 5 of 5
  runs alone and the others 3 of 3.
- `check-native-mobile-ratchets.ts --ios` passes and `check-discipline.ts` has 0 findings. The largest touched Swift file has 785 lines.
- Catalog against the base: 0 keys dropped, 0 existing values changed, 0 empty values, placeholders equal in all nine languages.

## Not covered

- NOT RUN: the app itself on a simulator or phone, paired with a computer, VoiceOver by hand, and a check of the translations by native
  speakers.
- Still English outside Korean or in every language, and not part of the findings: the words of the call itself in seven languages
  (`LiveVoiceL10n`), the chrome of the pull request label, reviewer, edit and file screens, the bot profile form, and the
  verbs of screen steps (`ThreadScreenCellParser`).

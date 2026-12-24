# iOS Build 31, lane 5: Legal opens blank, and Decline shows a false error

## Goal

- Settings > About > Legal shows the legal page with a working Close button.
- Declining or answering a secret request from its sheet leaves no error in the thread. A request that really ended elsewhere still says so.

## Baseline & Audit Evidence

Base d5cc3eefae. Both findings were reported by the live QA of Build 30 on 2026-12-24.

### Legal

`SettingsLegalModalHost` (`apps/mobile-ios/Sources/Features/Settings/SettingsPageRegistry.swift:505-535` on d5cc3eefae) made its model in
`onAppear` and drew nothing until it had one. At the root of a stack that `onAppear` does not run while the page draws nothing. With its
own `NavigationStack` the page worked, because the stack is a view. The app navigator brings the stack itself and shows the page at its
root, so there it stayed empty, without a title or a Close button, in a full-screen cover that no swipe closes. (As a pushed page the old
code did get its `onAppear`.)

Hosts read for the same trap in `Features/Settings` and `Navigation`, and views with an optional model in the rest of `Sources`:

| Host | Until the model is there | Result |
|---|---|---|
| `SettingsLegalModalHost` | nothing | **broken, fixed** |
| `SettingsAccountDeleteLoaderHost` | spinner or error, with a title | fine |
| `SettingsScheduledTaskEditorRouteHost` (new and edit) | a list with a line of text and a title | fine |
| `SettingsStatefulPage` (most other registry pages), `SettingsProjectOverviewRouteHost` | model made in `init` | fine |
| `SettingsBotToolsHost`, `SettingsBotModelsHost`, `SettingsBotProfileHost`, `SettingsBotApiHost`, `SettingsBotProactiveHost` | model made in `init`, a section or spinner while loading | fine |
| `SettingsBotAvatarPreview` | spinner | fine |
| `ConnectAppsPageView`, `GoatRouteView` | `Color.clear`, a real view, so `onAppear` runs | fine |
| `GoatPresentedLayerView` | drawn only while its layer exists | fine |
| `NewTaskDraftRouteView` | the screen color | fine |
| `LibraryBotNotesFooterView`, `PullRequestFileScreenView`, `ThreadDetailView` | the page around it is drawn | fine |
| `GoatBotStallDockContainerView` | a stack around the empty dock | fine |
| `SettingsMachineDetailPage`, `WorkspacePadShell`, and the sheets of the bot, thread, board, project and Git screens | a tap or shortcut makes the model, and only then the sheet or palette opens | fine |

A simulator test opens the pages of the registry, except two named below, and agrees: Legal was the only empty one.

### Decline

`SecretRequestDock` reported "This request is already closed" in `onDisappear` unless `SecretRequestFlow.isAnswered` was set
(`apps/mobile-ios/Sources/Features/Secrets/SecretRequestDockCard.swift:120-124` on d5cc3eefae). An answer marks the card as answered, which
removes the dock, and then refreshes the thread. Only after that refresh did the flow set `isAnswered`. The same happens when the computer's
update overtakes its reply.

## Decisions

- The Legal model is made with the page, through `SettingsStatefulPage` as on the other pages.
- `SecretSaveLedger`, which already outlives the sheet, now knows per request whether an answer is on its way and whether one went through.
  The flow cannot know this: closing the sheet replaces it while its answer is still running.
- When a request closes while an answer from this phone is on its way, the thread waits for the outcome. If the answer went through, it
  says nothing. If the computer refused it, the notice appears then. As before, this holds only while the sheet is open.

## Active Branches/SHAs

| Branch | Owner | Scope | Base |
|---|---|---|---|
| `goat2_ios_b31_l5_legal_modal_secret_decline` | iOS Build 31, lane 5 | this entry | d5cc3eefae |

## Verification Proofs

| Check | Result |
|---|---|
| New simulator tests on the old sources | Legal: 3 of 5 fail (the legal page is blank, SettingsLegal is empty). Secrets: 3 of 5 fail with the false notice. The two tests for a request that ended elsewhere pass there, as they should. |
| The same tests with the fix, simulator iOS 27.3 | 10 of 10 pass |
| 13 secret, Settings, navigation and thread suites on the simulator, these ten tests included | 99 XCTest and 24 Swift Testing pass |
| `swift build --build-tests -Xswiftc -warnings-as-errors` | passed, 0 warnings |
| `swift test` on a Mac | 6,767 XCTest, 92 skipped, 0 failures. 904 Swift Testing passed |
| `check-native-mobile-ratchets.ts --ios`, `check-discipline.ts` | 0 files over the limit, 0 findings |
| Debug app with the preview client on the simulator | About > Legal shows the page of trygoat.ai/legal/ and Close returns to About, twice in a row |
| Independent review of c55f6f0690, Claude Opus 5.6, high, reading only | PASS, 0 P0, 0 P1, 1 P2, 4 P3. The P2 is the lost reply under Open Gaps. Wording and ledger tests were corrected after it |

Limits of the tests:

- The package test runner has no window scene. A full-screen cover never opens in it, and the secret sheet stays behind its privacy cover.
  The Legal tests host the layer that the cover shows, and the secret tests press the card's own buttons, which run the same flow.
- `testCloseLeavesLegal` uses a pushed page and also passes on the old sources. It guards the Close wiring.
- The page test leaves out Notifications and Microphone. They ask the system for a permission, which needs an app. Both use
  `SettingsStatefulPage`.
- The page test counts any scroll view as drawn, so it would not notice an empty list.
- The macOS run leaves out the three link tests of `Build26NewTaskListInboxTests` that wait for a mouse-up.

NOT RUN: declining a secret against a paired computer. The preview client does not keep answers, so its thread cannot show the race.
NOT RUN: a phone, the Release configuration, the opt-in CI jobs, Light and Dark evidence for a pull request, TestFlight.

## Open Gaps

- The two buttons on the Legal page use the system blue. Other Settings pages use the neutral ink.
- Close and the browser button of the Legal page have English accessibility labels only.
- If the reply to an answer is lost and the thread then shows the request closed, the notice still says that nothing more was sent, although
  the answer may have arrived. This is older than this change.
- An answer from the card without its sheet, or from a sheet closed while sending, that the computer refuses after the card is gone leaves
  no notice. This is older than this change too.

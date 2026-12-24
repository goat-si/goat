# iOS Build 32, lane L2: bot colour, steer, offline queue and other small fixes

## Goal

Fix eight findings of the Build 30 walkthrough (P2-5, P2-6, P2-7, P2-9, P3-3, P3-4, P3-7, P3-9) in `apps/mobile-ios`, with a failing test before each
fix and no change to the host or the text catalog.

## Baseline

`pr/ios-native-tf31-build31` at `d5cc3eefae`. Its build had 0 warnings.

## Causes and fixes

| Finding | Cause | Now |
|---|---|---|
| P2-5 New bot colour | The sheet sent its colour only after a tap on it. Without one the client made a colour from the name. | The colour on screen is always sent. |
| P2-6 Steer now | The app ignored `ThreadCard.canPromoteToSteer`, which the host computes for each running turn from what the agent supports. | `false` hides Steer now in the composer, the queue strip and the message menu, and sends queue instead. |
| P2-7 Queued messages | The floating control over the feed counted the same messages as the queue strip, in English. A send during an outage added a third notice. | The queue strip is the only one, and it says that the computer is offline. |
| P2-9 Removed machine | Nothing closed the page after the machine was removed. | The page closes and the Machines list shows. |
| P3-3 "(This computer)" | The default computer choices marked the paired computer that way. | It has its plain name. |
| P3-4 Memory folder | The path was fixed text. | The `memoryRootPath` the host reports shows in the path line and on both cards. |
| P3-7 Machine name twice | A thread without a title is named after its machine, and the line under it repeated that. | The line leaves out what the title says, also before "Offline". |
| P3-9 Submit answers | Inbox dropped `required: false`, so an optional question held back the request. | A blank optional question is left out. |

## Decisions

- **Steer without an answer from the host:** an older host sends no `canPromoteToSteer`. Steer now stays there, as in the shared client core, and the
  host decides. A thread that gathers follow-ups (`collect`) keeps doing so for an agent that cannot be steered.
- **Steer after a send:** the answer to a send says only that a turn runs. The view model then applies the card, because the host refuses
  steering while any turn starts, also for Codex and Claude, and allows it a moment later.
- **Queue sheet:** the queue strip offers edit, remove and retry, so the floating control's queue button is gone. Nothing in the app opens the
  `ThreadQueue` sheet any more. It stays registered, and removing it is a follow-up.
- **Removed machine:** the navigator goes back to the Machines list the page was opened from. Without one in the stack, a new list takes the
  place of the whole stack, because the page underneath can belong to the removed machine too (its Memory page links here). That also covers
  the iPad, where a page opened from a link fills the detail column. `SettingsMachineDetailPage.swift` changed only in its remove action and the two environment values that action uses.
- **Required questions:** a required question still needs an answer, and one without options needs typed text. A request whose questions are all
  optional still needs one answer, because the client refuses an empty one.
- **Memory folder:** the app keeps the reported folder until it quits. After a restart with the computer away, and with a host that reports none,
  it names `~/.goat2/memory`. The host's status is awaited for 250 ms after the file list, so a later one shows at the next refresh.

## For the integrator

The text catalog belongs to lane L1. These labels are English and Korean only until it has them. They are in `ThreadQueueHoldL10n`: Failed to
send, Queued message, Queued attachment, and Retry, Edit, Remove, Move up and Move down for a queued message. The older texts of that type
(such as "1 queued message") have the same limit. The catalog entry `source:%1$@ (This computer)` is now unused.

"(This computer)" is also in `Features/Bots/Chat/GoatBotParityCopy.swift`, which this lane must not touch.

## Checks

- **Red run:** 14 of 14 tests in `Build32FunctionalUXTests` failed against the old behaviour, with only new names and signatures added. One of them,
  about steering after a send, failed only on a send timeout, so it was rewritten with a host that answers.
- **Later tests:** that one and four added after the plan audit (a card that arrives after a send, threads that gather follow-ups, the page that
  fills the iPad column, a request with only blank optional questions) were run with their fixes taken out. All five failed.
- **Full `swift test`:** 6,780 XCTest tests, 92 skipped, 0 failures, and 904 Swift Testing tests, 0 failures, on the final code. Left out are the three link tests of
  `Build26NewTaskListInboxTests`, which wait for a mouse-up on macOS: `testALinkInADecisionOpensItsThread`, `testALinkInAQuestionOpensItsThread` and
  `testALinkInThePastDecisionsOpensItsThreadAndTheRowOpensItsOwn`.
- **One run in between had two failures** on the busy Mac (load 51 to 67): `testAllFivePriorityRealHubPathsEndToEnd` and
  `olderResponsePreservesNewInteractionDraft`. Both suites then passed 8 of 8 runs on their own, and the code they test is the same as in the base.
- **Build:** 0 compiler warnings. `check-native-mobile-ratchets.ts --ios` and `check-discipline.ts` report no findings.
- **iOS compile:** the package built for the iOS Simulator with 0 warnings, without the Rust client core.
- **Plan audit (Opus 5.6, high):** passed, no P0 or P1.
- **Code review (Opus 5.6, high), round 1:** passed at 72788d3671, no P0 or P1. Two P2 and two P3 were fixed after it, the behaviour ones with failing
  tests first: Steer now that stayed hidden after a send, a removed machine's page that could lead back to another page of that machine, an
  offline reason that came up to five seconds late, and a test that read source text. There was no second round, because the first had no P0 or P1.
- **NOT RUN:** the app on a simulator or a device, a paired host, VoiceOver, large text sizes, and any CI job.

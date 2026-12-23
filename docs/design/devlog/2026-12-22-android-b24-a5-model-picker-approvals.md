# Android: model picker, approvals and thread actions (Beta .24, lane A5)

2026-12-22 · base `goat2_android_b24_a1_slownet_instant_open` `e04e60fa0c4` · branch `goat2_android_b24_p0_a5_model_approvals` · audit
findings FR-10, FR-11, FR-12, FR-13, GP-11, GP-12, NQ-06, TD-03 and TD-04

Paths are relative to `apps/mobile-android/app/src/main/java/si/goat/mobile/`.

## What a person gets

| Finding | Now |
|---|---|
| FR-10 | The picker no longer offers "Plan". A model change in a Plan thread leaves the mode out, so the host accepts it. |
| FR-11 | Thinking, Ultracode, Context Window and the other options of a model can be set. OpenCode's `variant` is its reasoning. |
| FR-12 | Legacy models are hidden until asked for. The default model and the sub-provider are labelled. |
| FR-13 | Models of a signed-out or missing provider are disabled and say why. An unknown sign-in state stays usable. |
| GP-11 | A computer-use card offers "Always allow this session". |
| GP-12 | A provider's "Always allow" is shown and sent as `acceptAlways`. |
| NQ-06 | "yes" and Web's other exact approval words approve the card on screen. |
| TD-03 | A response can be read aloud and stopped. |
| TD-04 | A child or a fork has "Open parent thread" in its Thread actions menu. |

## Decisions

- Plan is sent only when the catalog of the thread's computer offers it.
- Bot chats hide the model options, because a bot's model choice does not send them.
- A typed approval is sent only for the card on screen, on the computer it came from, and when no button was pressed first. The
  audit marks NQ-06 as an owner decision. The lane brief asked for Web's rule, so that is what this does.
- A fork is found through the card's `forkedFrom.threadId`. It comes after the direct parent and the thread that launched it.
- A reading belongs to its thread's key. It goes on when the activity is built anew and ends when the thread closes. An
  object remembered by the screen does not work, because it is new after a rebuild.

## Verification

Code head: the commit "stop reading aloud when a rebuilt thread screen closes". Only this file changed after it. JDK 17.

- Red first: 14 of 15 tests of `Beta24ModelApprovalsTest` failed on `e04e60fa0c4`. The other one guards what already worked.
- The tests for the round 2 findings failed before their fixes. The reading was still on after the rebuilt thread closed, and the
  hostile text took 31 s. It takes 0.6 s now.
- `:app:testPreviewDebugUnitTest` and `:app:testPreviewDebugComposeUnitTest`: 4,503 tests, 0 failed, 14 skipped.
- `check-discipline` against the base: 0 findings. Native mobile ratchets 0/0. The largest Kotlin file is `ThreadViewModel.kt`, 796 lines.
- Headless renders of the model options, model rows and computer-use card in Light and Dark, English and Korean, from `36dbd4c2e3`.
- Review (Sonnet 5.6, high, two rounds, both FAIL). Round 1 found one P1, forks without a parent link, fixed in `cf508eefa0` and
  confirmed in round 2. Round 2 found one P1, a reading that went on after a rebuilt thread closed. It is fixed with a test. There
  was no third round, so nobody but the author checked that last fix.

## Open

- **Beta .25, merge back.** `resolveMergeBackTarget` (`features/threads/detail/ThreadRouteHeader.kt`) needs `launchedBy.kind == "fork"`. The host's
  launch kinds are `launch` and `promotion`, and a fork is recorded in `forkedFrom`. Merge back is therefore probably hidden for real
  forks. Inferred from code.
- **Reading aloud needs the `TTS_SERVICE` query in the manifest**, which lane A8 adds. Without it, Android 11 and later may not find a voice, and
  the app then says that it could not read the response.
- New Task can still preselect a model of a signed-out provider (`core/auth/LiveNewTaskAndHistoryCalls.kt`,
  `features/threads/newtask/NewTaskSendGate.kt`), as before.
- The card's buttons stay active while a typed answer is on its way (`features/threads/detail/ThreadFeedController.kt`). "yes" followed at once by
  Decline can still run the action.
- A computer-use card for one call of a script does not show the app name (`core/rpc/LiveGoatCoreClientFeedParser.kt`,
  `features/threads/detail/ThreadHeldInputsParser.kt`).
- An Antigravity provider reported as unavailable is not disabled.
- OpenCode's `variant` can go to another provider when the new model has no catalog entry.
- While the composer reads "Decline with feedback", nothing says that "yes" approves. Words outside Web's list still decline.
- NOT RUN: a real phone or emulator, with a real voice, audio focus or a paired host.
- NOT RUN: TalkBack.

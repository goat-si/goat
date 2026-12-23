# Android Beta .24 lane A1: New Task follows the project's and the computer's defaults

## Goal

New Task on Android starts where, how and with what the person set up: the project's workspace and model, the computer's
"Start from remote" and "Default machine", and this phone's "Use last project". A start never changes a computer's settings.

## Baseline & audit evidence

Branch `goat2_android_b24_p0_a1_newtask`, from `e88ae92503` (head of `pr/android-native-beta23`, three commits after the
`5fb707c076` the brief names). Findings from audit 2524, confirmed by reading the code and by failing tests:

| Finding | Cause at `e88ae92503` |
|---|---|
| ST-01 (P0) | `rememberNewTaskExecutionMachine` sent `update_settings {defaultExecutionMachine}` to the relaying computer |
| GP-14 (P0) | Every draft began and was reset as Local; `defaultThreadEnvMode` was never read |
| AS-02 (P0) | `buildNewTaskCatalog` hardcoded `useLastProject = true` |
| ST-02 (P1) | The chooser took the first connected machine, which could be a relayed one before the computer itself |
| NQ-02 (P1) | `startFromOrigin` began as false and was always sent |
| GP-15 (P1) | `loadNewTaskModels` dropped the project id |

## Decisions

- **Where the values come from.** `LiveNewTaskDefaults` listens to the `projects` and `settings` frames the phone already
  receives and adds the defaults to the New Task catalog. No new request is sent for them.
- **A default is not a choice.** A draft remembers whether the person chose the workspace, "Start from remote" and the model
  (`workspaceChosen`, `startFromOriginChosen`, `selectionChosen`, saved with it). Until then it follows the defaults, also when
  they arrive late. Choosing another project clears the first two, as before, and drops a model nobody picked. A queued or sent
  message stays as it was shown.
- **Drafts saved by an earlier version.** Local without a branch counts as not chosen, because every draft began that way. The
  model of such a draft is kept.
- **Default machine.** Same rules as `resolveDefaultExecutionMachine` in `packages/goat2-client`. An offline last machine gives
  way to the computer. A chosen machine or Hub that is offline is named on Choose project, and nothing starts elsewhere by itself.
  A relayed default machine is opened through its computer first, with Try again when that fails.
- **A project moves with a chosen default machine.** As in React Native (`initialDraftMachine.ts`), New thread opens the suggested
  project's copy on the machine the person chose, or on Hub, and No project there when it has no copy. With "Last used" the project
  stays where it is. React Native moves it then too, which would take the current project away from a phone paired with two
  computers that never changed the setting.
- **Last used machine.** Kept on the phone per computer (`goat_new_task_prefs`). A start on a paired computer is remembered too.
- **Hub.** The Home machine is `homeNodeId` of the fleet frames, which Android dropped. The Coordinator approved keeping it in
  `core/rpc/LiveGoatCoreClientFleetFrames.kt`, a file this lane does not own. It is read before the Rust projector, which may
  suppress a frame whose machines did not change.

## Known limits

- A relayed machine follows the "Start from remote" of the computer that relays it, as in React Native, because its own settings do
  not reach the phone. Before any settings arrive the value is on, the host's own default.
- Tapped before the settings arrive, New thread opens where it did before this change. React Native waits.
- Of a project's model options only the effort is sent, as for every New Task start before.
- A workspace default written only in a repository's `goat.json` is not read. Web does not read it for a draft either; React
  Native does.
- The new notices are in English, like the other texts of these screens.
- Computers whose "Default machine" an earlier version already overwrote keep that value until the person changes it.

## Proofs

`Beta24NewTaskDefaultMachineTest` sends the frames a computer sends to the live client and reads what the phone sends back.
Mounted screens need a JVM of their own and a list in `app/build.gradle.kts`, so the chooser's logic is composed without a window.

- Red on `e88ae92503`: the first form failed 17 of 17. The form of `4466fc3a50` failed 14 of 14, without the five tests that need
  new types. The tests added after the review were not run on the base.
- Review round 1 of `4466fc3a50` (separate session, read-only): FAIL with three P1. The project ignored the chosen default machine,
  relayed machines ignored "Start from remote", and the last project was lost at a restart. All three are fixed, and so are a lost
  answer that froze the defaults, a runtime mode that pinned the model, and queued drafts of an earlier version.
- Review round 2 of `179ad8662f`: PASS, no P0 or P1. Two P2 and one P3 were fixed afterwards and not reviewed again: a paired default
  machine is waited for until its projects arrived, and the automatic open gives way once the person left, picked or searches.
- Full `testPreviewDebugUnitTest` on `b513c9cdf9` (the last code commit), JDK 17: 3793 tests and 641 isolated screen tests, 0 failures,
  14 skipped. Native Android ratchets 0/0/0, `check-discipline` 0 findings.
- Choose project was drawn headless in Light (machine not available) and Dark (machine did not open) and looked at.
- NOT RUN: a real phone or emulator, the dev and production flavors, a release build.

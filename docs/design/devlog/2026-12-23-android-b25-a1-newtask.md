# Android Beta .25 lane A1: what New Task and New project send

## Goal

A new task on Android starts with the model, options, branch and files the person chose. New project can create its GitHub
repository, as React Native does.

## Baseline & audit evidence

Branch `goat2_android_b25_a1_newtask`, from `a609bec603` (`pr/android-native-beta24`). Findings come from parity audit 2625 and from
the composer token audit. All were confirmed in the code and by tests that failed first.

| Finding | Cause at `a609bec603` |
|---|---|
| D1-NEW-04, N-01, FR-11 | Every effort was sent as `reasoningEffort`. Speed, Persistent, Thinking and Ultracode were never sent, and saved drafts dropped them |
| D1-NEW-11, FR-13 | The default was the first listed model, also of a signed-out provider, and the send gate read lists the live client never fills |
| RP-09 | `publish_repository` had no caller |
| NQ-05 | A pasted image over 10 MB was dropped |
| NQ-10 | The branch picker could not create a branch |
| N-08 | The draft kept `origin/x`. The checkout itself was refused too, because it named neither a thread nor `cwdOnlyIntent` |
| CT-14 | The caret was guessed from a text comparison, so a mention picked before a word could eat its first letters |
| CT-16 | Unsent draft rows showed raw Markdown links |
| CT-28, CT-35 | An app was mentioned as plain text, and pasted `thread:` and `app:` links sent no context record |

## Decisions

- **One encoder.** `newTaskModelSelection` uses `ModelSwitchOptionsSanitizer`, as a thread's model switch does. An option the model does
  not describe is not sent. The project's own model keeps its options as well; before, only its effort was read.
- **A chosen model is never swapped silently.** A model whose provider signed out stays chosen, Send is off, and the draft says what to
  do. The models are read again when the computer sends its providers, so signing in there turns Send back on. A queued task whose
  account is gone returns to its draft instead of starting on another account or on the default model.
- **A chosen model may be missing for a moment.** The host lists a provider without models while it checks a new sign-in
  (`goat2-host-engines/src/providers/auth.rs`), and a disabled provider is not listed. The draft keeps the choice, Send is off, and the
  draft says the computer does not offer that model now. This also applies after the draft moves to a machine that lacks the model.
- **Relayed machines** send their providers only when asked. While such a draft waits for a model and is on screen, it asks again every
  5 seconds.
- **No speed unless chosen.** A model starts without a speed, so the computer's own service tier applies.
- **Publishing starts from a title.** Only a project created from its title alone gets a folder with Git and a first commit from the host
  (`goat2-host-projects/src/projects/named.rs`). With "Publish to GitHub" on, the folder fields are therefore hidden. The repository is
  private, as in React Native and iOS. The option shows only when the computer reports a signed-in GitHub publish account. Once it
  is on, it stays on when the person picks another machine, and "Add project" waits until that machine has an account too. It is asked
  again every 5 seconds while the switch is on.
- **Own `publish_repository` frame.** `LiveLibraryAndMemoryClients.publishRepository` omits `cwdOnlyIntent`, and the host refuses a Git
  write without a thread or that intent (`execute_10_16.rs`). New project sends the frame itself.
- **Lost answers.** A project whose answer was lost is asked for again under the same request key, so it is not made twice. A publish
  without an answer says to check GitHub.
- **Create branch** follows web: only for a Local draft on a paired computer, from the commit checked out there. A new worktree only
  chooses its base, and a relayed machine keeps its checkout.
- **Pasted images** are read and shrunk off the main thread, and Send waits for them.
- **"Add existing folder" needs a folder path.** A bare title would make a new project there.

## Known limits

- When the computer's only provider is turned off while a draft is open, its list becomes empty and the draft keeps the old one. Send
  stays on and the host refuses the start. No other model is used.
- A queued task that is delivered while its provider is being checked returns to its draft with its model, and is not tried again.
- While a chosen account is missing, the draft and its settings can show the icon and options of an account whose name starts the same
  (`ComposerModelOption.resolve`). Send is off then.
- When the computer's own speed is Fast and nobody chose one, the speed menu still marks the first speed, Standard. The mark comes from
  `features/threads/detail/ModelPickerState.kt`, which this lane does not own. What is sent is right.
- After a mention is picked in the middle of a text, the shared field puts its caret at the end
  (`designsystem/components/ComposerTextFieldSync.kt`, not owned by this lane). The menu follows the caret from the next key on.
- Animations over 10 MB are still left out, as in React Native.
- The refusal the outbox saves with a draft is in English, like the other refusals of the controller. The line beside Send is translated.
- `publish_repository` waits 15 seconds, the limit of `LiveViewHostRpc`. A slower publish shows "has not answered" and may still finish.
- Publishing an existing repository from the Git screen is lane A3's part of RP-09.

## Proofs

`Beta25NewTaskTest` sends the frames a computer sends to the live client and reads what leaves the phone. Its fake computer refuses what
the host refuses. `Beta25NewTaskPartsTest` has the parts.

- Red on the base: 16 of the first 17 tests failed. The other one guards that a new worktree only chooses its base. The five mention
  tests failed 5 of 5 before their fixes, and the two tests from the self-review failed 2 of 2.
- `Beta24NewTaskDefaultMachineTest`: its fake models now describe their effort, as every host model does. An undescribed effort is no
  longer sent.
- `AndroidTF5EWireAndWave11FTest`: the same change to its fake model.
- Red after the first review: the eight new or extended tests failed 8 of 8 before their fixes. One of them first failed on a wrong machine
  name, so it was run again with the old rule put back, and failed because "Add project" was on.
- Full `:app:testPreviewDebugUnitTest` (JDK 17, one worker): 4037 tests, 0 failures, 13 skipped, on `e1a9ed1431`.
- `check-native-mobile-ratchets.ts` 0 / 0 and `check-discipline.ts a609bec603 HEAD` 0 findings. The longest owned production file has
  790 lines.
- Light and Dark headless renders of New project, the branch picker, the settings and the blocked Send were looked at before the first
  review. The texts added after it were not rendered again.

## Review

Round 1 (Sonnet 5.6, high) on `b66c1c8d7a`: FAIL with one P1. A chosen model was replaced by another provider's while the computer checked a
new sign-in. That P1, its four P2 and three of its P3 findings (account matching, the lost commit reason, "Add existing folder") are fixed.
A project whose folder is `.` still cannot create a branch.

Round 2 (same reviewer) on `bf398b69e2`: PASS, no P0 or P1. Its P2, a GitHub sign-in on the computer that New project never noticed, is
fixed in `e1a9ed1431` with a test that failed first. That fix came after the last review round. Its P3 findings are under Known limits,
except that no test catches the old model list signal or checks that the 5 second questions to a relayed machine stop.

## Not run

- NOT RUN: emulator, device or live host. No screenshot from `goat-dev` was uploaded as PR evidence.
- NOT RUN: a signed or Release build.

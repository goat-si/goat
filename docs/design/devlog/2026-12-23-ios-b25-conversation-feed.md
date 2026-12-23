# iOS: conversation feed actions and huge diffs (Build 25, I5)

## Goal

A thread on the phone says why work failed, offers the way on, and opens what it lists. A diff of 20,000 lines opens without
building every row.

Base: 03779827608 (slow network lane).

## What changed

- **FR-02.** A failed workspace preparation has "Retry" and, for a setup script that waits for approval, "Continue without
  setup". An older failure that a later attempt or run replaced keeps its text only.
- **RP-05.** The worktree setup card has "Work locally".
- **FR-01.** A failed, stopped or unknown end of a run has a row with the host's reason, unless the log already explains it.
- **FR-15.** A provider retry reads as retrying, recovered or stopped. Only the last failure reads as an error.
- **FR-03, FR-04.** GOAT tool rows use the labels of the web app. A Code Mode cell lists its calls with status, error and time.
- **FR-05.** The recorded work of a provider's own agent opens from the feed and from the Agents sheet.
- **FR-06.** Find and history search open the folded turn that hides the match, also when the same match is opened again.
- **RP-01.** A fork opens with the conversation before it.
- **RP-04.** A stop the machine could not carry out says so.
- **BT-05.** Cards in replies send, submit and fill the composer.
- **TD-02, TD-03.** Replies and messages can be quoted. Replies can be read aloud and stopped.
- **Huge diffs.** Rows are built lazily.

## Decisions

- **Skip only where the host accepts it.** `retry_preparation` refuses `skipSetup` for anything but a `setup_script` failure with
  `setupScriptApproval`, so the button appears only there. "Retry" follows `canRetry`.
- **Work locally** cancels the setup and starts a new thread in the project folder with the waiting messages and their files,
  as React Native does, then opens it. The machine cannot move the thread itself: without a ready worktree it has no folder
  (`ThreadCard.resolved_cwd`), and `change_thread_workspace` refuses it. The files are read before the setup is cancelled.
  The messages go as they were edited and ordered last, with their context records and the thread's account and model. The
  files are also sent before the cancel. A second try after a lost answer repeats the very same command, so one thread starts. The old thread stays, with its message
  held. The button is absent once the thread has work of its own. Android still calls `change_thread_workspace` here
  (`ThreadFeedController.kt`), which the machine refuses. That needs its own fix.
- **Diffs that do not wrap** sit in a sideways scroll view. A lazy stack in there builds every row at once, so that mode
  draws 400 rows and adds 800 per tap. Wrapped diffs use the lazy stack of the screen and need no limit.
- **Labels** come from `packages/shared/src/goatMcpToolPresentation.ts` and
  `packages/contracts/src/agentSurface/registry.ts`. They are a copy (272 labels) and need an update when those files change.
- **Reading aloud** leaves out code, diagrams and web addresses, uses a voice of the text's language, and stops when the
  thread's screen goes away.
- **A card's message** is sent on its own. The draft and its attachments stay. A tap during another send waits for it.
- **Older agents.** The Agents sheet names every agent of the thread, so its work is looked up in older lines when the lines on
  the phone do not hold it.

## Verification Proofs

- The first nine tests of `Build25ConversationFeedTests` ran on the base first. All nine failed (29 assertions).
- `Build25ConversationActionsTests` and `Build25WorkLocallyTests` cover the actions and screens added after that. They use new
  types, so they do not compile on the base.
- Independent review of 0de43b55f7, round 1: 1 P1, 2 P2, 1 P3. The P1 was Work locally moving the thread, which the machine
  refuses. The first test had hidden it with a refusal of its own making. The new tests answer as the machine does. Both P2s
  (a card tapped during a send lost its message, older agents could not be opened) are fixed with tests. The P3 stays: the
  huge diff test measures time and not rows.
- Round 2, on 8de868c459: 2 P1, 2 P2, 2 P3, all in Work locally except one P3. An edited message started with its old text,
  a retry with files could start a second thread, the account and the context records were not carried over, the action was
  offered again after it had worked, and an old agent was looked up again on every refresh. All are fixed. The P1s and P2s
  were reproduced by tests first. These last fixes had no third review, because two rounds are the limit.
- Renders in Light and Dark (`Build25ConversationRenderTests`) showed the calls of a Code Mode cell a second time as raw data.
  Fixed with a test that failed first.
- Full `swift test`: 5,188 tests, 85 skipped, 2 failures. The base has the same two: `testTheWorkDotStopsWhenTheAppGoesAway` and
  `testTheThreadsTabShowsNoMadeUpFace`.
- `swift build --build-tests`: no warnings.
- `xcodebuild build` of `GOAT2Native`, Debug, for the simulator: passed.
- `check-native-mobile-ratchets --ios`: 0 of 0.
- NOT RUN: the app paired with a GOAT Dev host. Pairing needs the Rust client core, and the build Mac has no iOS Rust targets
  (`build-goat-pen-rs.sh preflight ios` exits 3). The Dev app without the core opened on GOAT Dev iPad and showed that pairing
  is not available.
- NOT RUN: read aloud with a real voice, and VoiceOver.
- NOT RUN: Work locally on a thread behind a hub.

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
- **Work locally** cancels a running setup, changes the workspace to the project folder, then releases the queue, which the
  cancel holds. The machine refuses the change until the setup has stopped. Those refusals are tried again for up to 15
  seconds. The card stays with its reason until the queue is released.
- **Diffs that do not wrap** sit in a sideways scroll view. A lazy stack in there builds every row at once, so that mode
  draws 400 rows and adds 800 per tap. Wrapped diffs use the lazy stack of the screen and need no limit.
- **Labels** come from `packages/shared/src/goatMcpToolPresentation.ts` and
  `packages/contracts/src/agentSurface/registry.ts`. They are a copy (272 labels) and need an update when those files change.
- **Reading aloud** leaves out code, diagrams and web addresses, uses a voice of the text's language, and stops when the
  thread's screen goes away.
- **A card's message** is sent on its own. The draft and its attachments stay.

## Verification Proofs

- The first nine tests of `Build25ConversationFeedTests` ran on the base first. All nine failed (29 assertions).
- `Build25ConversationActionsTests` covers the actions and screens added after that. They use new types, so they do not
  compile on the base. One of them, for a queue that could not be released, failed before its fix.
- Full `swift test`: 5,174 tests, 85 skipped, 2 failures. The base has the same two: `testTheWorkDotStopsWhenTheAppGoesAway` and
  `testTheThreadsTabShowsNoMadeUpFace`.
- `swift build --build-tests`: no warnings.
- `xcodebuild build` of `GOAT2Native`, Debug, for the simulator: passed.
- `check-native-mobile-ratchets --ios`: 0 of 0.

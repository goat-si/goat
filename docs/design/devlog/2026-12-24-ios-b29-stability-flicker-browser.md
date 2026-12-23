# iOS Build 29: blank feed, browser after a disconnect, and two wrong names (lane L4)

## Goal

Four faults of Build 28 are gone: the feed that went blank while a long reply streamed, a browser that looked open after a failed
load, the prompt shown as the name of a scheduled task, and a new task whose header and Board asked the wrong computer.

## Baseline

- Base: `a2bc885377` (`pr/ios-native-tf28-build28`; its app code is that of `bba27b6504`, the uploaded build).
- Source: open gaps 1 and 4 of `2026-12-24-ios-native-build28-ship.md`, gap 1 of `2026-12-22-ios-native-build23-release.md`, and two browser
  tests that lane L2 saw fail 20 of 20 and 10 of 10 when they run alone.

## Causes and decisions

### Blank feed

- **Cause.** A `LazyVStack` gives each row it has not laid out the average height of those it has. The streaming reply was one of its rows.
  With 42 rows and a reply of 32K characters the feed claimed to be 222,000 to 342,000 pt high. Each piece of the reply changed the
  assumed height of all rows above, so the end moved by thousands of points, and the stack had no row at the old offset. The rescue of
  Build 27 then searched for the end while the next piece moved it again. The test logs the line of the live QA: `Thread feed blank`,
  `end=missing`, `shown=0`, `row=streaming-tail`.
- **Not the cause.** The text view and the append of Build 28 lane L3. The row never lost its height in any looked-at frame, and that code
  is unchanged, so its speed is too.
- **Fix.** The reply and the last rows stand below the lazy stack in the same scroll view (`ThreadFeedEagerRows`). Their real height counts,
  and no estimate depends on them.
- **How many rows.** 4 when a feed opens. New rows join them. With more than 24, all but 12 go to the lazy stack at once, but only while the
  feed follows the end and each of them ends more than a screen above it. While the reader is somewhere else no row changes stacks, so
  there can be more than 24. A reply that is being written is never handed over.
- **Web visuals.** These rows are mounted below the screen too, and their visuals ask for one of the two places there. One that nobody sees no
  longer pauses one that is seen.
- The rescue stays. It listens to the rows of the lazy stack only, because the ones below it stay mounted.

### Browser after a disconnect

- **Cause.** A new subscriber hears the current state of the connection. For a load that had just failed this was `disconnected`, and that
  event always set the browser to `live`, with no capabilities and no way to load.
- **Fix.** Only a browser that was open says that its machine left. A first load that failed stays failed, and one that still waits says at
  once that it failed. If its answer comes after all, the browser opens and says that the machine left, which an existing test asks for.
  The next connection loads the browser. No existing test was changed.

### Name of a scheduled task

- The Rust core keeps the tasks in a map by their ID, and the row looked for a list. It reads both now.

### New task after a failover

- **Cause.** A started task opened under an ID that did not name its computer. The header, Board and computer use history get only that ID and
  asked the active computer, which is another one after a failover. A thread opened from the list has the full ID.
- **Fix.** `NewTaskDestinations` opens the task under the ID the list gives it. `WorkspaceViewModel+HotShellPerf` is not touched.

## Verification

Observed on 2026-12-24.

- iOS 27.3 simulator, without the Rust core: `Build29StreamingFeedTests` looks at every display frame for a visible row and at samples of
  the drawn pixels, while a reply grows to 32K, is replaced by the next message, is sent again from its start, and is replaced by the
  saved message. It also covers 16 turns, a reader above the reply, and a reader in a finished reply while 40 messages arrive.
  - With the original feed view: 6 of the first 7 tests fail. In the first run 43 of 260, 88 of 106 and 27 of 92 frames had no row.
  - With the fix: all 8 pass, no frame without a row and no blank picture.
  - With rows handed over by their number alone, as in the first version, the reader in the finished reply moves by 12,000 pt.
- Together with 21 more classes of the feed, streaming text, web visuals and browser, at `e4c2ce1aa5`: 339 tests, 1 skipped, 0 failures.
- The tests of the other three faults failed before their fixes and pass after them.
- `testLoadFailureRetriesByItselfWhenTheMachineReturns` and `testFailedLoadDoesNotScheduleTimerRetry`: 20 of 20 alone each, and their
  classes 5 of 5.
- `swift build --build-tests -Xswiftc -warnings-as-errors`: no warnings.
- `swift test` at `e4c2ce1aa5`: 6,426 XCTest tests, 88 skipped, 0 failures, and 871 Swift Testing tests passed. Left out are the three link
  tests of `Build26NewTaskListInboxTests` that wait for a mouse-up on this Mac.
- check-native-mobile-ratchets passes, and check-discipline has 0 findings against `bba27b6504`.

NOT RUN: a phone, the app paired with a host, a real failover, an iOS build that links the Rust core (the map of tasks was tested with JSON in
the shape of `ScheduledTasksDomainState`), memory with many mounted rows, live HTML cards among those rows, CI, TestFlight.

## Review

Independent review by Claude Opus 5.6 at high effort, reading only.

- Round 1 (`3fb8ab11e6`): 0 P0, 1 P1, 1 P2, 3 P3. P1: rows were handed to the lazy stack by their number alone, also while the reader looked at
  them. P2: a web visual below the screen could pause a visible one. Both are fixed in `e4c2ce1aa5`, with tests.
- Round 2 (`e4c2ce1aa5`): PASS, 0 P0, 0 P1, 2 P2, which are the first two items below. No app code changed after it.

## Open

- P2: with only short rows at the end, the last 12 can be less than two screens high, and then no row is handed over. The mounted rows grow
  with the turn, which costs memory and layout work. Handing over the rows that may leave, once there are 12, would fix it.
- P2: a web visual that comes on screen can take the place of another visible one while a hidden one keeps its own.
- When the next message of a turn starts, its text takes the row of the one before, whose text is away until the next page read. The
  screen is not blank, but the reader sees the text go and come back.
- The bot chat has its own lazy stack with the streaming reply in it, so the same cause can apply there. Not tested and not changed.
- A very long finished reply further up still changes the estimate when the reader scrolls to it.
- With one more message below, a row far above can lose 30 pt, and the reader's place moves by that. The original view does the same.
- `Build27BlankFeedTests.testFoldingATallTurnDuringARunKeepsRowsOnScreen` fails about 1 of 8 times on its first height, with the original view
  too (17,772 instead of more than 17,891).
- If the computer of a browser cannot be resolved at all, its session stream ends, and a later connection does not reload that screen.
  Found in review, older than this lane.
- There is no UI test for a fold that opens many rows among those below the lazy stack, only unit tests of the rule.

# Android Beta .26: Browser, Computer and Phone Use, closing terminals, one chip size

Branch `goat2_android_b26_use_chips_terminal`, based on the Beta .25 A9 leaf
`7f8b977603e14ec8c7faa9682a2c2478c1fa5f4e` (A2, A4 and A9). The integration takes `BASE_SHA..HEAD`.
Android only. No host, contract, iOS or React Native change.

## What changed for the person

**A thread shows only what is open now**

- A computer that says "no device is open in a thread" is believed. Before, an empty list fell back to every device of the computer, so
  phones nobody had opened appeared in every thread.
- The device list is read every 5 seconds while the thread is on screen, and at once after a shutdown and a failed picture. An unreachable
  computer is asked just as often, and one whose version has no such list every 30 seconds. Each computer has its own list, and each request goes to the computer of the thread.
- A device screen that opened while the computer was away shows its picture as soon as the computer answers.
- "Remove from thread" takes a device out of one thread and leaves it running. Hosts answer 404 to phones on that route today
  (`phone_device_preview_tests.rs`). The app then hides the action and says why. An unreachable computer keeps it for another try.
- The browser view follows the host's list of tabs. Closing one moves on to the next, closing the last returns to the thread, and a new
  tab does not take over the screen.
- A close that got lost while the host dropped frames is found. The host lists its tabs again under the same subscription, so the old
  check by subscription could not see it. `owner_stream_lagged` now starts a new list.
- Tabs without a known owner, left by a desktop app that went away, are no longer shown as open.
- Stop shows only while an agent step runs on something open. A run that ended by itself says so, and does not look like an emergency stop.
- Without a page or window the dock is empty. The thread's browser card has a close button.
- The texts of these screens are in nine languages.

**Closing terminals**

- `closeTerminal(environmentId, threadId, terminalId)` takes all three from the row. The thread is always sent, and the machine when the
  computer is behind a relay. Nothing is sent when the computer cannot be resolved. Before, a listed terminal that had never been opened
  could be closed on the default computer.
- Each row has a close button of 48 dp, a swipe and a long press menu. "Close all exited terminals (N)" is above the list. The terminal
  screen has a close button in its header.
- Running, starting, reconnecting and waiting terminals ask first. Ended ones close at once. What the row says is read again when the person
  taps and when they confirm.
- The row and the number go at once, and return with the reason and a retry when the computer refuses.
- Late frames and lists asked for before the close do not bring a terminal back. A list asked for after it can, in case a number is given out again.
- A relayed computer refuses to close a terminal that is already gone. The app then reads the list and treats a missing one as closed.
- Without `terminal:operate` the buttons are dim and explain why.
- The terminal chip keeps its place on the Threads tab, without a number when nothing runs (owner decision).

**One chip size.** `GoatPillChip` draws a 34 dp pill in a 48 dp touch box. The machine chip, `GoatCompactChip`, `GoatInboxPill`,
`GoatCountFilterChip`, `PullRequestFilterChip`, the artifact kinds and `GoatLibraryChip` use it. The Bots header keeps its taller pill.

**Small differences to iOS**

- P3-I3: `localhost` in a terminal is the terminal's computer. It opens there on a direct connection, else the app says where it is.
- P3-I5: a pairing or approval link printed in a terminal does not open. A10 has `MarkdownAppLinks.isWebLinkNeverFromAMessage`, which this
  base lacks. `isTerminalLinkRefused` is a local check on `GoatDeepLink` and can be replaced by it when both are together.
- P3-I8, P3-I9: tasks started by an app event, or by a trigger this app does not know, are listed read-only with pause and resume. They
  were left out, or shown as 09:00 on weekdays.
- P3-I10: a new task can be given to a bot. Its runs go to the bot's chat.
- P3-B3: an artifact text up to 1 MiB opens offline. The total stays at 1 MiB, so the newest long text replaces older ones.
- The picked project no longer hides running bot code in the Bots row, as on iOS. The row still holds coding work only.

## Decisions

- "Close all" takes exited terminals only. A lost connection reports an error, and its shell may still run.
- The stop request is allowed a moment longer than the button shows. A step can end between seeing the button and tapping it, and a stop
  must not be ignored.
- A close is remembered per computer and number, at most 512 of them, until the phone or a newer list opens that number again.

## Verification

- **Full suite**, JDK 17, `:app:testPreviewDebugUnitTest -Pkotlin.compiler.execution.strategy=in-process` at 6871aa4c82: exit 0.
  4157 tests in the shared JVM (13 skipped) and 658 in the isolated Compose task (1 skipped), no failures. After it, bba08f0213 only
  put one assertion back into the pairing sheet test. That class and the new tests ran again, exit 0.
- **A test that failed now and then.** `pairDetentSheetRendersFormAndPrimaryActionButtonInsideVisibleBounds` failed in 3 of 4 complete runs of
  the shared JVM here, and in single runs of Beta .24 A7 and Beta .25 A9. It passes alone. It used Compose's shared frame clock, and has
  its own now, with the same assertions. `Beta22MediaDecodingGalleryTest.aGifPlaysInTheFeedAndInTheViewer` failed in one run and passed in the others.
- **Red first.** Most of the code was written before its tests. So the old behaviour was put back item by item, and the new tests ran
  against it: 40 of 63 failed, plus the chip, cache and missing route tests in an earlier round. The rest are guards or older tests.
  The three fixes after review round 2 and the wording of device problems also failed before their fix.
- `check-native-mobile-ratchets.ts --android`: pass, no production file of 800 lines or more. `check-discipline.ts`: 0 findings.
- **Older tests changed on purpose.** App event tasks are listed now, the chip label is 14 sp, the device notice and the close question use
  localized strings, a stop button needs a running step, and the icon of an empty view is always muted.
- NOT RUN: a device or an emulator, a paired computer, screenshots in Light and Dark. The pull request needs those screenshots.
- NOT RUN: iOS, web, Rust.

## Review

Independent review by `anthropic/claude-opus-5-6` at high effort, read only, two rounds.

- Round 1 at 7e82319562: 0 P0, 1 P1, 5 P2, 4 P3. The P1 was a device picture that never started when the first list failed.
- Round 2 at cdabe75005: 0 P0, 0 P1, 2 P2, 1 P3, ready. These three are fixed in e24248ae33.
- Later commits were not reviewed again:
  - 67ae28cede keeps to the terminals already on screen after a close.
  - 27078d2095 words device problems in the person's language. A last check against the brief found English there, and in the history of
    computer use.
  - The rest changes tests only.

## Open

- An MCP app or a visual can still open a `goat.si/pair` link (`McpAppSessionSurface.kt`, `openExternalHttpLink`). P3-I5 names it, and this
  lane covers only the terminal.
- "Remove from thread" works once the host opens that route to phones (host lane H2).
- `terminal_kill_session`, `b25_a4_kill_title` and `b25_a4_kill_body` are no longer used. They stay, so that the string files of other
  lanes do not conflict.

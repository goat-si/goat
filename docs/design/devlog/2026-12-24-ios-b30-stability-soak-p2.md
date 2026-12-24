# iOS Build 30: long replies, web visuals, two hubs and the last shared-core call (lane L2)

## Goal

Close the stability items that Builds 28 and 29 left open: a bot chat that goes blank while a long reply streams, feed rows that stay
mounted for a whole turn, a visible web visual that is paused for a hidden one, a thread that closes at a cold start with two hubs, a
test that fails now and then, and the bot record that iOS still built in Swift.

## Baseline

- Base: `2634dfb309` (`goat2`, holds Build 29 #7214 and #7205).
- Source: the open items of `2026-12-24-ios-b29-stability-flicker-browser.md`, `2026-12-24-ios-b29-cross-thread-core-ffi.md` and
  `2026-12-24-ios-native-build28-ship.md`.

## Causes and decisions

### Bot chat

- **Blank.** Same cause as in threads: the streaming reply was a row of the lazy stack. With the old layout and a reply of 32K characters
  the chat claimed to be 636,000 pt high and showed no row in many frames. The reply and the last rows now stand below the stack, by
  the rule of `ThreadFeedEagerRows`.
- **A reader inside the reply lost their line.** A lazy stack that ends above the screen moves its last rows into view when it is laid out
  again, by up to 5,000 pt. The bot chat did that with each piece of a reply, threads do not. `GoatBotSettledRows` compares what the
  settled rows show and lays them out only when that changed. It also compares the calendar day and the proposals that ran out.
- **The chat fell behind a fast reply**, in the old layout too. Each change of height cancelled the scroll that was waiting and asked for
  another. Now one scroll waits at a time.
- Long replies and proposal details the reader opened are kept in the view model, because a row that changes stacks is made anew.

### Rows of a long turn

- With only short rows, the last 12 were less than two screens high, and then no row was handed to the lazy stack. Now the rows that
  are more than a screen above the visible area go, at least 12 at once. What stays depends on the height of the screen.
- Still only while the feed follows its end. A reply that is being written is never handed over.

### Web visuals

- A visual that comes on screen takes the place of a hidden one first. A memory warning keeps a visible one.

### Cold start with two hubs

- The list saved by the last launch has computers of both hubs. The first hub that answered replaced it, so a computer only the other
  one knows was missing, and its open thread closed as if the computer had been removed.
- `WorkspaceSnapshot.awaitedMachineIDs` names saved computers that no hub has listed in this launch while a hub still has to answer.
  Their threads stay open. A hub that refuses the phone, is turned off or is removed is not waited for.
- The list of computers on screen is unchanged: such a computer still disappears from it until its hub answers.

### Fold test

- `testFoldingATallTurnDuringARunKeepsRowsOnScreen` compared two scroll heights. Both are guesses of the lazy stack: 15,472 or 15,891 pt
  folded and 17,772 to 23,771 pt open, with the same rows. It counts the rows now: 30 open, not 60 as its message said, because the
  fold hides the work and not the notes. No app code was wrong.

### Bot record and names

- `ComposerContextWireSerializer` takes the record from `bot_recipient_context_record`. A bot without a name is now sent under its ID.
- The three names outside the catalog already said GOAT2. A test holds them.

## Commits

| Branch | Commit | Content |
|---|---|---|
| `goat2_ios_b30_l2_stability_p2` | `0b8f8b5343` | all six items, review round 1 |
| | `ef8fba4450` | fixes of round 1, review round 2 |
| | `6bb98eb2c6` | fixes of round 2, last code commit |

## Verification

Observed on 2026-12-24.

- At `6bb98eb2c6`, `swift build --build-tests -Xswiftc -warnings-as-errors`: 0 warnings.
- At `6bb98eb2c6`, `swift test`: 6,547 XCTest, 89 skipped, 0 failures, and 878 Swift Testing passed. Left out are the three link tests of
  `Build26NewTaskListInboxTests` that wait for a mouse-up.
- iOS 27.3 simulator on another Mac, without the Rust core, at `6bb98eb2c6`: the fold test passed 20 of 20,
  and 9 classes of feed, bot chat and web visuals passed with 93 tests, 0 failures.
- The same at `ef8fba4450`, 22 classes of feed, bot chat and web visuals: 280 passed, 0 failures.
- Fold test before the change: 1 of 20 failed, with the numbers of Build 29.
- With each fix switched off its test fails: blank bot reply, reader inside the reply, 184 mounted rows for 180
  messages, earlier messages on scroll, both web visual tests, the cold-start tests, a hub turned off, a list that arrives during a
  snapshot. The test of the fast reply failed without `GoatBotSettledRows`. That the cancelled scrolls held the chat back was seen in
  a trace, not in a test of its own. Not shown either: that an opened reply would fold without its state in the view model.
- With the real Rust core linked on macOS, in a scratch copy: 80 tests in 4 classes, 0 failures. The copy needed `finishShake` of
  `BotFacePicture.swift` stubbed, as in Build 29. iOS is not affected.
- check-native-mobile-ratchets passes. check-discipline: 0 findings against `2634dfb309`.

NOT RUN: a phone, the app paired with a host, two real hubs, an iOS build that links the Rust core, screenshots for a pull request (none was
opened), CI, TestFlight, memory measured in MB.

## Review

Claude Opus 5.6 at high effort, reading only.

- Round 1 (`0b8f8b5343`): BLOCK. 1 P1, 1 P2, 3 P3. P1: scrolling up no longer loaded earlier bot messages. All fixed, except that the
  test of the GOAT2 names stays.
- Round 2 (`ef8fba4450`): PASS. 0 P0, 0 P1, 1 P2, 2 P3. All fixed in `6bb98eb2c6`, which no reviewer has read.

## Open

- While a reader is scrolled up, new rows below them stay mounted without a limit. They are handed over once the reader is back at the end.
  Handing them over earlier would move the reader's place.
- A paired computer that never sends a list keeps the thread of a removed computer open until the app starts again.
- If the app is closed before the slow hub answers, the saved list has lost that hub's computers for the next start.
- With one more message below, a row far above can still lose about 30 pt (Build 29).

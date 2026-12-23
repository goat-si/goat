# iOS Build 27: Inbox answers across computers, and no raw text in bot chats

## Goal

A request of another computer can be answered from the Inbox on the phone, and a bot chat shows results of its work as short rows
instead of the host's internal lines.

## Base

- BASE_SHA `c0f9b6ac4507ea964c7d57b378a121b01d1369f6`: `4157e15ea2` (Build 26 lane 5) merged with `63563fd8c4` (Build 26 lane 10), no
  conflicts and no lost texts. Build 27 integration takes `BASE_SHA..HEAD`.
- Branch `goat2_ios_b27_inbox_and_bot_raw`, no pull request.

## What changed

| Item | Now |
| --- | --- |
| I1 | Permission comes from the computer's own settings. The state of a request is separate: ready, needs loading, loading, failed, owner only, answered |
| I2 | An open or focused card that has only a summary, or a shortened copy, reads its thread. Up to three older pages are searched |
| I3 | The exact request id when the list has one, else the request on screen while it is open, else the same kind and words, else the newest of the kind. The answer carries the real request id, options and question id |
| I4 | An item without a match is still refused |
| I5 | Loading, failed with Retry and Open thread, owner only, and "This connection cannot ..." only when the permission is missing. Nine languages |
| I6 | A retry with an unknown outcome keeps its request key. A decided one gets a new key |
| Kind chips | 34 pt capsule in a 44 pt target |
| Work results | One folded row for each worker or scheduled task, grouped when they follow each other. They still count as unread |
| Stalls | No message while the stall dock shows the same stall |
| Failed runs | A sentence, with the raw words behind Details |
| Photos without words | No file name as text. Documents keep their names |
| Clean view | The unused `evaluateCleanView` and its tests are removed |
| `threads_bots_fold_running` | All nine languages. The Threads tab still shows coding work only (D5) |

## Decisions

- **Which request an answer goes to:** the card passes the id of the request it showed. If another request was read since, the answer is
  refused and the card asks the person to look again.
- **Owner only:** a full access escalation (`escalation_` ids) and notices of Codex hooks are answered on the computer itself.
- **Recognizing a result:** the typed `work` field first. On hosts without it, a line with source `fallback` and kind `result` that repeats
  an earlier `child.reported` summary, or the host's own scheduled task line. Words such as "finished:" alone never fold a message.
- **When in doubt it stays a message:** a report with a NEEDS INPUT question, a report without words, and the recap of a silent worker.
- **Equal reports:** `child.reported` has no title. When two workers said the same, the row has no link to a thread.
- **Pages:** the host writes a result minutes after the report, so saved history and older pages also count.

## Review

Independent, `anthropic/claude-opus-5-6` at high, two rounds, source reading only.

Round 1 (`8a025dad31`): 1 P0, 3 P1, 4 P2 and P3s. All P0, P1 and P2 findings are fixed in `ba6a782cf5`, apart from the silent worker's recap,
which needs the typed field.

| Finding | Fix |
| --- | --- |
| P0: a tap could approve the next request, which was never on screen | every action names the request shown |
| P1: folded rows turned back into raw text as the chat grew | reports from saved history and older pages, and a known result stays one |
| P1: a result that asks the person something was folded away | the host's footer rule |
| P1: an approval the outbox delivered in vain could not be given again | the refusal makes the request answerable, and a refusal while connected is not queued |

Round 2 (`ba6a782cf5`): the P0 and all P1s confirmed fixed. One new P1, one P2 and five P3. Fixed in `29a38010ad`: the P1 (an isolated deinit that
can abort on iOS 26.0), the P2 (a result that opened another worker's thread) and two P3. That commit had no review of its own,
because two rounds are the limit.

## Verification

- Red first: all 21 Inbox tests and the bot tests failed on `5ebe318780`. The tests of both review rounds fail without their fixes.
- Full suite, build with tests and Simulator build: see the table below.
- Native ratchets 0 / 0, `check-ratchets` exit 0, `check-discipline` against the base 0 findings. The longest changed Swift source has 680 lines.
- Text catalog: 15 entries added, 0 lost, 0 changed.
- The new rows and cards were rendered on macOS in Korean, Light and Dark, and looked at.

| Check on `29a38010ad` | Result |
| --- | --- |
| swift build --build-tests | succeeded, 0 compiler warnings |
| swift test (macbookpro2) | 5522 XCTest tests with 0 failures (86 skipped), 871 Swift Testing tests passed |
| GOAT2Native Debug, iOS Simulator | succeeded, no compiler warnings |

NOT RUN: the app on a Simulator or phone, and answers against a live host.
NOT RUN: the iOS build with the Rust client core linked. No Mac in reach had the library, so code behind `canImport(GoatClientCore)` was
not compiled.
NOT RUN: the full suite on mac-studio. `testALinkInADecisionOpensItsThread` (Build 26) waits forever for a mouse event there, on the base too.

## Open Gaps

- P3: when two requests have the same words and time, a failed read after an answer shows "Waiting for thread update" without Retry.
- P3: a group of results takes the id of its first row, so an older result that joins it can move the scroll position.
- P3: an open card reads its access from the live lists on every render.
- A host that sends the typed `work` field makes the matching by words unnecessary.

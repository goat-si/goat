# Android Beta .26: Inbox answers from any device, and the bot chat without raw text

Branch `goat2_android_b26_inbox_and_bot_raw`, on the Beta .25 A8 tip.
`BASE_SHA=e4f8e7b1db494072e89aee50d70f5613f173a139`

## Goal

- A request of another computer can be read and answered in the phone's Inbox.
- The bot chat shows results, notices and failures as short lines. Raw text stays one tap away, and no webhook post is lost.
- P3-I7, P3-I11 and P3-I12 of the parity audit.

## What changed

| Item | Change |
|---|---|
| A1 | `canOperate` comes from the scopes of the computer that takes the answer. Unknown means no. |
| A2 | An open card that is only a summary reads its thread through `ensureThreadSubscribed` (`LiveInboxRequestLoader`). `observeThread` is not used, so it does not count as a visit. |
| A3 | `LiveInboxThreadRequests` finds the request by id, then by kind and words, then as the newest of its kind. `ThreadLogNotes` keeps the open requests of the log, also those an agent made without an item. |
| A4 | Handoff and secret cards need the real request too. |
| A5 | The text about an ended provider process shows only when that is so. New texts for loading, failure with Retry and Open thread, and full access requests, in nine languages. |
| Part 6 | Results of workers and scheduled tasks are one row that opens. Rows in a row join. Webhook posts show as quiet lines. Failures are one sentence with Details. Briefings have their header. |
| P3-I7 | The empty thread list says which side to update when the phone and the computer share no protocol version. |
| P3-I11 | The main bot's settings offer the default work machine, with the editor the members use. |
| P3-I12 | Saving connector instructions first reads what the computer has. A text changed elsewhere is shown before it can be replaced. A refresh keeps the text being typed. |

## Decisions

- **An older computer names no work.** Its line becomes a row only when `source` is `fallback` and title, state and text repeat a `child.reported`
  line that came before it. The words " finished: " alone never make a row. When two workers report the same words, the row has no thread link.
- **A result that asks something** (`NEEDS INPUT:`) is open and never joins other results.
- **An approval without its command** cannot be allowed. The card says that the request could not be loaded.
- **After an answer** the next request of the same thread waits five seconds, so it does not appear under a finger that is about to tap.
- **Two paired computers.** When the computer that asks is paired too, its own card stays and the summary from the other one is hidden.
- **Full access requests** (`escalation_`) are answered in GOAT on the computer that asks. The host refuses them from a phone.

## Checks

The new tests use types that the base does not have, so they cannot compile there. For the red run the old behaviour was put back at 16 places and
the tests ran against that: 41 of 52 failed, each on the behaviour it names. The other 11 also pass with the old behaviour and guard against going too far.
Tests added later for review findings were run once without their fix, and six of them failed as expected.

On 8c8e1f8439, JDK 17, one Gradle worker:

- `:app:testPreviewDebugUnitTest` with its isolated Compose task: 659 Compose tests (1 skipped) and 4155 unit tests (13 skipped), 0 failed.
- `node scripts/check-native-mobile-ratchets.ts --android`: all three 0 / 0. The longest changed production file has 799 lines.
- `node scripts/check-discipline.ts`: 0 findings.

Gradle ran with a 4 GB heap. With the 2 GB that was asked for, the Kotlin compiler ran out of memory.

**Unstable tests.** The full suite ran five times. The last run is the green one. Each run before it had failures:

| Test | Cause |
|---|---|
| `AndroidTF5AWireAndCoreTest` s4_02 | Its computer never sent `phone_hello`, which a real one always sends first. The test now sends it. |
| `LiveTF4AndroidInterfacesInboxCommandValueTest` cGateR1 | It built a request reference with its parts in the wrong order. Corrected. |
| `Beta25BotsConnectorsInboxTest` gp06 | It tapped again while the page still saved. It now waits, for at most ten seconds. |
| `Beta24ThreadOpenScreenTest`, five tests, once | Not explained. They run on the real clock. The class passed three times alone and in the later full runs. Not changed. |
| `AndroidBlindSpotCoreRobolectricTest` pair sheet, once | Not explained. It measures after a fixed number of frames. It passed three times alone and in the other full runs. Not changed. |

## Review

Two rounds, read-only, by another agent.

- Round 1 on 919390809d: one P0 and six P2. An open card could show the title of a newer request and answer the older one. 5485ec7d92 fixes the P0 and five P2.
  The sixth stays on purpose: a `phone_hello` without scopes is an older pairing, which may operate, and the thread list shares that rule.
- Round 2 on 5485ec7d92: the P0 is fixed. One new P1 and two P2. A handoff taken over counted for the next one of the same card. 8ec9d940ad fixes all three.
- No review has seen 8ec9d940ad or the two test commits after it. The P1 has a test that fails without the fix.

## Open

- **Search in the Bots header (owner request, for Central Integration).** It arrived after review round 2 and is not in this branch. Today the search field is the
  first item of the list (`features/bots/tab/BotsScreen.kt:126-130`, shown from two bots on). Wanted: a search button of 48 dp in the header beside the plus
  button, which opens and closes the field as on the Threads tab (`features/threads/list/ThreadsTabHeader.kt:176-242`). Closing should also clear the query.

- **The Inbox badge** can still count a request twice when both computers are paired. The count comes from `LiveGoatCoreClientFrames.kt`, outside this lane.
- **Newer computers** will name finished work (`user.notified.work`). The phone reads the field, but the host in this tree does not write it.
- NOT RUN: a phone or emulator against a live computer, TalkBack on a device, and screenshots in Light and Dark.

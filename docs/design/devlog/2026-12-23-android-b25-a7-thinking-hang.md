# Android Beta .25 lane A7: a running thread hangs on "Thinking"

## Goal

A person sends a message, leaves the running thread and comes back, also after a change of network. The thread shows what the agent
thinks, writes and runs, and whether it still works. Before, only a timer and "Thinking" were left.

## Baseline & audit evidence

Branch `goat2_android_b25_a7_thinking_hang`, from `409f0b2d01` (lane A2). Reported by the owner from a real phone. The causes R1 to R19
come from the audit the coordinator attached, and were confirmed by reading the code at `409f0b2d01`.

| Cause | What happened at `409f0b2d01` | Now |
|---|---|---|
| R1 | A return waited for the page before it subscribed | With history and a last line it subscribes at once, and the page is read beside it. A first open gives the page 2 s |
| R2 | The old page, still sliding out, ended the subscription of the new one | Each screen has its own token. Only the last one to leave ends the subscription |
| R3, R4 | Reasoning and answers had no row until they were finished | Both get a row with their first words |
| R5 | One text buffer for the whole thread. The end of any item cleared it | Text is kept for each item. A missing piece is asked for with `resync_item` |
| R6 | A closed connection ended the turn on the phone | It only shows the thread as offline |
| R8, R12 | A resume carries no fold, so an end or a start outside the page was missed | The card in `thread_caught_up` is read when there is no fold. A card or fold older than the newest line decides nothing |
| R9 | The connection was only tested after the app had been away | It is tested on every change of network, also when an earlier test is still open |
| R11 | Subscriptions were cleaned up by the thread's computer | They are cleaned up by the connection that carries them |
| R15 | A page removed rows that still ran | They stay, and a page older than the newest live line never changes the running state |
| R16 | A subscription that ended with an error counted as live | It is asked for again, with growing pauses |
| R17 | `thread_reset` left the running state behind | It clears rows, running state and live text |
| R18 | Going to the background forgot the thread on screen | It is only left out of the presence frame |
| R19 | The transcript of a provider's own agent was read once | It is read again every 3 s while the agent works |
| Security | A link that the shared Rust code had refused was opened after all | One check decides for every renderer and for the tap. Pairing, approval, sign-in and git confirmation never open from a message, also not through a `goat.si` or `trygoat.ai` web link that Android hands back to the app |
| Work locally | A lost start was remembered in memory only, and repeated forever | It is on disk before it is sent. After 25 minutes the app warns and does not send it again by itself |

## Decisions

- **Run boundaries decide whether a thread works.** An end the phone only guessed is marked as such (`ThreadRunBoundary.isEndGuessed`),
  and only such an end can be taken back.
- **A relayed card without `activeRunId` proves nothing**, because an older computer never sends it. Only its status can say that the
  thread is idle. Whether a card is relayed is read from the frame, since a hub passes the card on unchanged.
- **The live answer's row has an empty body.** Its words stay in the thread's text flow, which Bot Chat draws as well.
- **`remote_outdated` is not asked for again**, because only an update of that computer helps.
- **A fork whose first messages are too large for one frame** is subscribed once more without them.
- **The Work locally warning names the button as "Work locally" in every language**, because the button itself is not translated.
- **Changed expectation.** `M3IntAndroidRound5Session2FixesTest` demanded that a lost connection and the end of one text end the turn. Both
  are what R5 and R6 describe as the fault, so the test now demands the opposite and starts its turns with `run.started`, as a computer does.

## For the integrator: Bot Chat

`GoatBotOnScreenTracker.kt` compiles unchanged and keeps working through the old calls. With these three lines in
`GoatBotOnScreenEffect`, Bot Chat holds a token of its own:

```kotlin
val screen = Any()                                      // before markOnScreen
presenceClient?.enterThread(env, rawTid, screen)        // replaces setActiveThreadPresence
presenceClient?.leaveThread(env, rawTid, screen)        // replaces clearActiveThreadPresence, in onDispose
```

Until then, a Bot Chat page that opens while another Bot Chat page of the same thread slides out can still lose its subscription.

## Active branches/SHAs

| Branch | Owner | Scope | SHA (2026-12-23) |
|---|---|---|---|
| `goat2_android_b25_a7_thinking_hang` | A7 | red tests | `31966b9732` |
| | | the fixes | `955c65e1b3`, `48eeeb4630` |
| | | the fixes for review round 1 | `4b011a30fd` |
| | | the fixes for review round 2 | `db52104c55` |

## Verification proofs

Observed on 2026-12-23, JDK 17, `previewDebug`.

- Full unit and Compose suite on `db52104c55`: 4,752 tests, 0 failures, 14 skipped (658 mounted-screen tests and 4,094 others).
- `Beta25ActiveTurnReentryTest`: 48 tests. On `409f0b2d01`, 30 of the first 32 failed. The other two guard what already worked
  (`r4_anUnfinishedAnswerGoesWithItsTurn`, `r9_aConnectionThatAnswersStays`). Of the 16 written later, 15 were seen to fail, before
  their fix or with it taken out. `r8_aReportOlderThanThePageDoesNotWakeTheThread` never failed on its own, because two checks cover it.
- Earlier full runs found three faults of this lane, all fixed: reasoning could take the row of a running command
  (`Beta21FeedForkApprovalsMediaGenTest`), a notice in the middle of a turn wiped the live answer (`AndroidTF5AWireAndCoreTest`), and the
  old expectation named under Decisions.
- `node scripts/check-native-mobile-ratchets.ts --android`: 0 / 0 on all three. `node scripts/check-discipline.ts`: 0 findings. The
  longest changed production file has 797 lines.
- Classes listed in `isolatedComposeRobolectricPatterns` (`app/build.gradle.kts`) fail when picked with `--tests`, because each needs a
  JVM of its own. Only a run without that filter counts for them.
- Independent review by claude-opus-5-6 (high). Plan: NEAR-PASS, ten findings, all taken in. Code, round 1 on `48eeeb4630`: FAIL, one P1
  (pairing through a `goat.si` web link), two P2 and two P3, all fixed
  except the Bot Chat remainder below. Round 2 on `4b011a30fd`: PASS, no P0 or P1. Its two P2, a link in a PDF attachment and the sign-in
  button of a handoff in the thread and the inbox, were closed with the same check afterwards. No review has read that last change.

NOT RUN: emulator or device, a real change between Wi-Fi and 5G, a real computer over Pen or through a hub, a signed build, and the
screenshots a PR needs. Whether Android has verified the app for `goat.si` and `trygoat.ai` was not checked.

## Open gaps

1. On a device: leave and come back during a long turn, on Wi-Fi and 5G, and change the network in between.
2. The three lines for Bot Chat above.
3. A web page that itself sends the browser on to a pairing link is outside the message check. The pairing screen still asks first.
4. An MCP app card opens links with its own code (`features/devtools/mcpapp/McpAppSessionSurface.kt`, `openExternalHttpLink`). It shows the
   whole address first. That folder belongs to another lane, which should add `isWebLinkNeverFromAMessage` there.

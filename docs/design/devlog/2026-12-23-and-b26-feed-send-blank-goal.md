# Android Beta .26: feed, sending and one line for goal and agents

## Goal

A message with a photo shows in the thread at once, also offline, and shows once. The feed keeps its rows and the reader's place. The
goal, the running work and the agents share one line above the composer, and its Stop never ends the main turn. The gaps the audit found
against iOS are closed.

## Baseline & audit evidence

Branch `goat2_android_b26_feed_send_blank_goal`, from `02ec9f565e9852c9c315b5c875b51e21181fac62` (lane A10, with A2 and A7). The causes
come from the audit for iOS Build 27 and Android Beta .26 that the coordinator attached. They were confirmed by reading the code at the base.

| Item | At the base | Now |
|---|---|---|
| A1 | No bubble until the files were up, and the composer stayed locked | The message is saved first, shows at once, and uploads from the outbox. The size is still checked before that |
| A2 | An offline photo had no picture | `MessageAttachmentRef.localUri` draws the file on the phone |
| A3, A4 | Two bubbles for one message, and a new row key when the copy arrived | Matched by request id, then files, then text. The row keeps its key |
| AN-1 | Any change of the newest message pulled a reader to the end | Only a message sent here does. One that comes with an earlier page does not |
| AN-2 | A thread without rows was blank | "No conversation yet" or "Tool calls are hidden", in nine languages |
| AN-3 | `thread_reset` emptied the feed | The rows stay until the replay or a page arrives, except for `thread_missing` |
| AN-4 | A finished answer collapsed for a frame | Its text is in the row before the live text goes |
| AN-5 to AN-9 | Creeping text, wrong row index, a jump to the end on a shorter list, animated heights | Fixed, see `ThreadFeedStabilityHelper.kt` and `ThreadFeedList.kt` |
| P4-1, P4-2 | Stop beside the agents ended the main turn. Clear had no question | `ThreadStatusLine` and its sheet. Stop ends agents or background work. Clear asks first |
| P4-4 to P4-7 | A stale Computer Use card, a finished goal that stayed, no shared height limit, an inset without floating controls | Fixed |
| P3-I1 | Edit and resend could run twice after a lost answer | The request id is on disk before the request leaves |
| P3-I4, I5, I13 to I17 | Cold send, MCP app links, Load more, Git marks, line comments, dictation at the caret, Computer Use history | Fixed |

AN-10 (every store change redraws all rows) was not part of this lane and is open.

## Decisions

- **P3-B1 and P3-I2 are a separate patch**, agreed with the coordinator. Their code exists only on `pr/android-native-beta25`.
- **A message whose file still goes up has not been sent.** The Rust outbox counts it as sent once it is claimed, and holds it for a person
  when the claim is lost. `core/rpc/OutboxUploads.kt` remembers on disk which messages have not left, and queues those again under the same
  request id. The mark goes just before `send_input`, so a message that did leave is still held.
- **Stop asks the idle thread before its children**, because a child that ends wakes the thread.
- **An upload that fails stays in the waiting row** with Retry. At the base the text and files went back into the composer.
- **Changed expectations.** Two older photo tests expected `Accepted` at once and now wait for the delivery.
  `LiveMessageDeliveryTest` expected an empty outbox after a failed upload and now expects the kept message.
  `Beta21ComposerBannersSlashBgWorkTest` tests the new line in place of the old banners, and the new order of Stop.

## For the integrator

1. Transplant `02ec9f565e..HEAD` onto the new base.
2. Three files conflict with `pr/android-native-beta25` (`fb54d30aea`): `FilesBrowserScreen.kt`, `McpAppSessionSurface.kt` and
   `NewTaskDraftComposer.kt`. Take the version of `pr/android-native-beta25` for all three, then apply `and-b26-conflict-resolutions.patch`.
   `McpAppSessionSurface.kt` needs nothing more, because P3-I5 is there already.
3. Apply `and-b26-a3-followup.patch` for P3-B1 and P3-I2.

## Active branches/SHAs

| Branch | Scope | SHA (2026-12-23) |
|---|---|---|
| `goat2_android_b26_feed_send_blank_goal` | the lane | `c435ea4ed1` |
| | the waiting photo test in a sandbox of its own | `94b210f451` |
| | the fixes for review round 1 | `b6871a32a6` |
| | the two P2 of review round 2 | `4ed0dc675f` |
| | two comments in tests | `6373422608` |

## Verification proofs

Observed on 2026-12-23, JDK 17, `previewDebug`, one worker, Kotlin in process. The heap was 4 GB, because 2 GB ran out while compiling.

- Full unit and Compose suite on `4ed0dc675f`: 4,846 tests, 0 failures, 14 skipped. The run before it, on the same commit, had one failure:
  `MediaActionsTest` reported an exception left by a preference read of an earlier test (open gap 5). `6373422608` only adds two comments
  to tests. Their two classes passed again.
- Full suite on the merge with `fb54d30aea` and both patches: 5,206 tests, 0 failures, 14 skipped. Both patches, applied to a fresh merge, give
  exactly the tree that was tested. An earlier full run there found two faults of the patch, both fixed: a test that did not refuse the
  refresh, and a file over the 600 lines its folder allows.
- Five full runs were killed or stopped: by the kernel or a lost daemon while other builds used the memory, or by hand for newer code. They do not count.
- Red first: with the base's production code, the tests of this lane gave 32 failures. Without the P3-B1 and P3-I2 fixes, their tests
  gave 7. `Beta26UploadHoldTest` has 8 tests. Without queuing again, 4 of the first 6 fail. Without the step that says a message left, the test that
  holds a sent message fails. The two written after round 2 failed before their fix. The two later tests of the patch failed with their fix taken out.
- `node scripts/check-native-mobile-ratchets.ts`: 0 on all four. `node scripts/check-discipline.ts` against the base: 0 findings. The longest
  changed production file has 794 lines.
- Independent review by claude-opus-5-6 (high), source reading only. Round 1: FAIL, one P1 (the message held after a cut off upload), five P2 and
  three P3. Round 2 on `b6871a32a6`: PASS, no P0 or P1, two P2, fixed in `4ed0dc675f`. No review has read that last change or the later
  move of the merge check into `PullRequestMergeHead.kt`.

NOT RUN: emulator or device, a real computer over Pen, a real change of network, a signed build, the Rust core with this Kotlin code (the tests
use a fake with its rules), the screenshots a PR needs, and `scripts/check-ratchets.ts` (no `node_modules` here).

## Open gaps

1. On a device: send a large photo and change the network, end the app and lock the phone during the upload.
2. Two uploads that a lost connection cut off can hold back new ones for up to about 125 s. The messages then go by themselves. More uploads at once
   would keep more files of up to 50 MB in memory.
3. A text that waits behind an upload in its thread says that the computer does not respond, although it is connected.
4. When the Agents page cannot open, a tap no longer scrolls to the agents in the feed.
5. `AppPreferencesStore.preloadAsync` can outlive a test and fail the next one that uses `runTest`. This lane did not change it.

# Android Beta .22, lane A5: steer, sync, branches and the thread screen

Branch `goat2_android_b22_a5_thread_steer_sync_branches`, based on `pr/android-native-beta21` 9ae95ae4ca. Scope: audit G4
(`TS-02`, `TS-10..18`, `TS-20..23`, `A06`), the thread items `A01`, `A02`, `A04`, `A09`, `A15`, `A18`, `B01`, `B03`,
`B05..B12`, `G01`, `G04`, `G07`, `G3-09` and `IA1-02/06/14/15/16`.

## Decisions

- **Steer intent comes from the log.** `ThreadLogFacts.kt` joins `input.accepted`, `input.steering`, `input.delivered` and the
  checkpoint fold across history pages and live lines, because an older page can hold a message whose delivery line was read on
  the page after it. A steer the agent declined becomes an ordinary queued message again.
- **Branches** port `packages/goat2-client/src/branchTree.ts` (`ThreadBranchProjection.kt`). A turn whose start is not loaded yet
  stays visible.
- **Long absence.** Thread subscriptions always carry `allowReplayGap`: the registered parameters are sent again with a newer cursor
  after every reconnect, and the host reads the flag only together with a cursor (`crates/goat2-host-ws/src/ws/replay.rs`). The
  app cannot reach `should_offer_allow_replay_gap` through a binding this lane owns. The skipped lines load through
  `history_backfill` while the thread stays on screen. The Rust session issues those requests: it drops an answer whose request
  id it does not know (`ThreadReplayGapFiller.kt`).
- **Pull to refresh** (`ThreadRefresher.kt`) asks the host for an answer first. When none comes within 4 s it closes the
  connection, dials at once and subscribes again. A restarted computer can leave a socket that still counts as open. It
  closes through `teardownForRedial`, because `disconnectHost` is the person's own Disconnect and drops what other screens
  subscribed to.
- **"Syncing messages…"** has its own flag (`ThreadSyncStore.kt`). The header drew from a reduced copy of the state that left the
  flag out. The mounted test found that.
- **"End computer use"** cannot revoke one app: the host refuses `revoke_computer_use_app` from phones
  (`crates/goat2-host-ws/src/ws/phone_policy.rs`). It sends `stop_computer_use`, which a phone may send. That stops computer use for
  the whole computer until a person resumes it there, so the button asks first and says so.
- **Compact before send** follows RN `contextWindow.ts:258-370`: only Claude, at least 200k tokens, idle for 70 minutes, unless the
  setting is off. The phone sends `/compact` and queues the message behind it. A command such as `/status` never compacts.
- **"Resume at reset" is gone** because the host refuses that setting from a phone.
- **A long press on a link** opens the message actions, which list "Copy link" and "Copy path" for each link in the message.
- **A steer stays where it was sent** (`ThreadSteerOrder.kt`, a port of `packages/contracts-rs/src/steerOrder.ts`). The log writes
  an item when it finishes, so a command on screen when the steer was sent used to jump below it, and a queued message turned
  into a steer sat above the whole turn. One difference from the reference: the host's start time of an item comes before the
  moment the phone first showed it. The order is then the same after the thread is opened again.

## Review

Round 1 (one P1, five P2) found that a queued message names its sender in `source.kind`, so messages the person queued were taken
for child reports and hidden; that a refresh used `disconnectHost`; that the refresh stopped waiting before the page load was
counted; that the gap filler's answers were dropped by the Rust session; that three more delivery texts reached the person; and
that a declined steer kept its badge. All are fixed with tests. The two transport tests drive the real `LiveGoatCoreClient`.

Round 2 (one P1, one P2) found that the filled gap ran through the code for live lines: old turns closed the running one, cleared
its text and replaced open requests, and "Load earlier" went away once the gap was closed. A part of the past now has its own
merge (`ThreadHistoryMerge.kt`), which only adds messages and finished turns. The notice before compacting also stays away after a
change of provider and after "Don't ask again".

Round 3 (one P1, one P2, two P3) found that this merge treated the missed lines as older than everything on screen. They are newer
than what showed before the phone went away, so a command stayed "Running", an approval answered on the desktop stayed open, and
a cancelled message showed as sent. The merge now finishes, answers and removes such rows, and takes the time a steer was read.

Round 4 (one P2) found that the new steer order pulled rows of the running turn up past the previous turn's answer, which made that
older turn look like the latest one. The steer now moves down instead. The reference still pulls rows up.

Round 5 (one P2) found that the steer then also moved below a message queued after it. Such a message now stays below the steer.

Round 6 (one P2) found the same for a steer promoted from the queue with "Steer now". Messages that had not reached the agent by then
now keep the order they were sent in.

Round 7 passed. It noted (P3) that a steer the agent declined kept its first place when it was sent again. It now takes the place
where it was sent again. The reviewer ran a port of the order rule over 35,000 random histories, and 20,000 more with declined and
cancelled messages, and found no other fault. The histories follow the reviewer's model of the host, every item had a start time,
and the port is not the Kotlin code. Without a start time the log decides, as in the reference.

## Live QA questions from the iOS lane

- **Steer order.** Android had the fault. See the decision above.
- **Files, Terminal and Git after a cold link.** The header follows the workspace as it loads, and a mounted test covers that. One
  link form failed: a thread id that names its machine (`goat2-remote:<machine>:<thread>`) matched no card, so Files and Terminal
  never showed. `GoatThreadRef.withBareThreadId` now reads the machine out of it.

## Integration notes

- `LiveGoatCoreClientActions.kt` (another lane) ignores the result of `cancelOutboxEntry`. A message that is being sent at that
  moment is not cancelled, although the app reports it as cancelled. The edit guard on `SENDING` leaves only a short race.
- An edited message always gets a new `clientRequestId`: it goes back to the composer and `sendMessageWithOptions` makes one per
  send, so the retired id (`outbox_delivery/mutations.rs`) is never used again.

- `GoatRoute.ThreadReview` now carries `turnRunId`, and the changed-files card passes it. `DevToolsDestinations.kt` belongs to
  another lane and still ignores it, so the review opens on its default range. It needs one `selectTurn(turnRunId)` call on the
  `DiffViewerViewModel`.
- The socket lifecycle and `goat-pen-core` are unchanged here (lane A9).

## Verification

- `Beta22ThreadSteerSyncBranchesTest` (22) and `Beta22ThreadSteerSyncBranchesHistoryTest` (15) pass. With 14 behaviours put back to
  their old form 14 tests fail, and with the review fixes, the steer order or the link fix taken out the tests for them fail.
- `check-native-mobile-ratchets.ts` 0/0/0 and `check-discipline.ts` 0 findings.
- Existing tests changed because the contract changed: the 500-message cap (`ThreadPerfE120HzTest`), "Resume at reset"
  (`Beta17DetailP0WorktreeAutoTest`), and a source scan that follows the composer to its new file (`Beta18LiveVoiceV2Test`).
- `Wave12FGoatBotFullTest.b2_dayLabelUsesLocaleUsAndUtc` fails on this host: its JDK writes a narrow no-break space before "AM".
- `M3IntAndroidRound4FixesTest.uniFfiPenSocketProxyDispatchesStrictlyOffJnaThreadInFifoOrder` depends on timing. It and the date label test above also
  fail on the base commit.
- NOT RUN: `check-ratchets.ts` (no `node_modules` in this worktree), emulator or device check, screenshots.

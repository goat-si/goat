# iOS Build 31, lane 3: Bot Chat history, sync, refusals and the composer logo

Branch `goat2_ios_b31_l3_bot_scroll_sync_composer_logo` off `origin/pr/ios-native-tf31-build31` at `d5cc3eefae`. Only
`apps/mobile-ios` and this file change. No Rust crate, FFI or `Cargo.lock` change.

The owner tried Build 30 on his iPhone and reported four things. A second QA run on the Simulator confirmed the first one: 30 questions,
the chat stopped at the nineteenth, and a tap on "Load earlier messages" jumped from the nineteenth to the sixth.

## 1. The chat stopped after about ten messages, and one reply showed twice

**Why it stopped.** Four causes, each enough on its own:

- The row at the top asked for older messages once, when it was first built. At that moment the chat still follows its end, so it asked for
  nothing, and it is not built again. A page with only tool calls had the same effect.
- A chat that was opened again first shows the saved messages. Their position in the log was not taken over. When the computer's page was
  shorter than what was saved, the chat had no position at all and offered no older messages.
- The chat kept 400 rows. Older pages past that were dropped on arrival.
- After a page, the chat scrolled to its old first row in the same moment. The new rows were not laid out yet, so this did nothing.

**Why it showed twice.** The computer logs a reply as a message and again as a copy for the person. The app drops the copy when both are on
one page. Bot Chat joined separately read pages by row ID, and the two have different IDs.

**Fix.** Bot Chat now reads through the same line store as a thread (`ThreadHistoryPageStore`) and builds its rows from all lines the phone
holds. A page replaces every row from its first line on, by log position (`GoatBotChatWindow.swift`). What was read before that, the reply
being written and unsent messages stay. A live page therefore cannot shorten the history that was read.

After a long absence the newest page can start far after what was read. When the reader had read back, up to 2,000 lines between are fetched.
On a slow link the earlier rows stay on screen meanwhile. Otherwise the earlier rows go, and scrolling up reads them again in order. A chat
with more than 400 rows is cut only while it can go on from the first row that stays.

The chat asks for older messages from the scroll position, as a thread does, and goes on for up to 12 pages while none shows a message.
`GoatBotFeedPlaceKeeper` holds the row that is read in the layout pass that brings the new rows, also under a finger. The button at the
top is at least 44 pt high.

## 2. "this command is not allowed on a phone connection"

**Why.** The computer pushes its bots after a connection. When they were not there within half a second, the app asked with `list_bots`.
`phone_policy.rs` never allows that from a phone for the computer itself, and `phone_denial.rs` answers with this sentence. The chat put it
into its banner, and nothing took it away.

**Fix.** The app never sends `list_bots` without a machine. A computer that still syncs is left out of the list and does not hide the bots of
the others. `rescan_global_skills` goes out only with `settings:write` and names the bot's own machine. A refusal during a sync is logged.
When it lasts for three tries the chat says "This device does not have permission to do that." in the app's language. A refused action of the
person says the same at once.

## 3. Recovery

- A roster that was still syncing cleared the open chat. The chat stays now, and its name, tabs and model follow.
- A failed first list waited for a tap. It is tried again when the workspace changes, and when the person returns.
- Returning from the background reads the chat again. The first two failures are not shown, because the connection is on its way.
- A stream that ends without an error is opened again.
- A new connection already led to a new read (`resubscribeFocusedThreadIfNeeded`). A test now holds that.
- A roster that had not come before the person looked at another screen is read when they return.

Rows, place, draft and a chat a link asked for stay, because the chat is not switched. After an absence with more new lines than one page
the earlier rows can go (see 1), and then the place goes with them.

An unsent message was matched with any message of the same words. With more history on screen an old "ok" could hide a waiting one, so only
lines written after the send count.

## 4. The model button

Thread, bot and new task composers show the provider's mark with the account's colour and a chevron at every height. The bot composer used a
plain glyph before and has the colour now. VoiceOver reads model, provider or account, effort and speed.

## Review

Round 1 on `e14f672b75`: FAIL with one P1, four P2 and five P3. The P1 was a hole in the middle of a chat after a long absence, with nothing
to show it. The P1, the P2 and the P3 about the window's position and the roster are fixed, each with a test that failed before, except the
position and the pull to refresh, which have none. Three P3 stay open:

- Hosts that reuse item IDs: an older row with the ID of a newer one is left out.
- VoiceOver reads the words "effort", "Persistent" and "Fast speed" of the model button in English, as the thread composer did before.
- The Simulator test of a scroll under a finger calls the delegate and does not set `isTracking`.

Round 2 on `893f4cf592`: PASS, no P0 and no P1, with one P2 and three P3. Three are fixed, each with a test that failed before: a gap of more
than 2,000 lines left a hole, an older page that came late ended the way up, and a newest page without any decodable line emptied the
chat. The fourth was the sentence about the place above. No review round ran on these last fixes, because two rounds are the limit.

## Checks

- The twelve first tests were written before the fix and run on the old code. Eight behaviours failed there, 25 assertions in all. The tests
  for the review findings failed before their fixes too.
- On `7bc2435bac`, the last commit with code: `swift build --build-tests` has 0 warnings. `swift test` ran 6,795 XCTest tests with 92 skipped
  and 0 failures, and 904 Swift Testing tests with 0 failures. The three known hanging AppKit link tests of
  `Build26NewTaskListInboxTests` were left out.
- Simulator (`GOAT Dev iPhone`) on the same commit: `Build31Bot*` and `Build30Streaming*`, 109 tests, 0 failures. The wider run of bot,
  composer, Build 30 and Build 31 classes had 552 tests, 6 skipped, and 1 failure.
- That failure is `Build20ComposerQueueOutboxTests.testS2_P0_2_NativeDispatchHonorsBackoffReconcilesStaleInFlightAndRequeuesAbortedBatch`.
  It also failed in 1 of 20 repeats on a quiet machine. The likely reason is that the queue run after a connection overlaps the one the test
  starts. Neither the test nor `LiveGoatCoreClient+PendingOutbox.swift` changed here.
- `check-native-mobile-ratchets.ts --ios` and `check-discipline.ts`: 0 findings.
- NOT RUN: the app on a real iPhone, a Simulator paired to a live Dev host, a spoken VoiceOver pass, the intermittent test on the base commit,
  and TestFlight.

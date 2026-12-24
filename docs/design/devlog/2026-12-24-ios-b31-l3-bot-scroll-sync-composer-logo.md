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
being written and unsent messages stay. A live page therefore cannot shorten the history that was read. Gaps after a long absence are closed.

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

Rows, place, draft and a chat a link asked for stay, because the chat is not switched.

An unsent message was matched with any message of the same words. With more history on screen an old "ok" could hide a waiting one, so only
lines written after the send count.

## 4. The model button

Thread, bot and new task composers show the provider's mark with the account's colour and a chevron at every height. The bot composer used a
plain glyph before and has the colour now. VoiceOver reads model, provider or account, effort and speed.

## Checks

- The twelve first tests were written before the fix and run on the old code. Eight behaviours failed there, 25 assertions in all.
- Full `swift test`: 6,788 XCTest tests, 92 skipped, 0 failures, and 904 Swift Testing tests, 0 failures. The three known hanging AppKit link
  tests of `Build26NewTaskListInboxTests` were left out.

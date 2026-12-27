# Android: a question in the bot chat is chosen first, then sent

Branch `fix/android-choose-then-send`, native Android only (`apps/mobile-android`).

## Why

A tap on an option in the bot chat sent the answer at once. The owner decided for all apps that a person chooses, can
still change the choice, and sends with a visible button.

## What the card does now

- A tap marks an option, with a radio look and the selected state for TalkBack. "Something else" opens a field, takes the
  choice back, and stays chosen on a second tap. The words that were typed stay when an option is chosen instead.
- One button, "Send answer", sends both kinds. It is off until there is something to send, says "Sending…" while the
  answer is on its way, and may take two lines at the largest text. The button of the thread card may too.
- The choice is saved as the option (value and label), never as its row. When that option is gone after a restore, nothing
  is chosen.
- After the computer accepted an answer, the card is closed at once, as in a thread. Only the shown chat remembers this. A
  fresh load shows what the log has, so an answer that never reached the log opens the question again.
- A withdrawn question says that it was withdrawn. It no longer shows "Dismissed" as the words of the person.

- "Something else" is offered only when the question allows own words. When the engine that asked is gone, the card says so
  and sends nothing.
- A request that one tap cannot answer (several questions, several choices, no options) is shown on the card of a thread.

## What goes to the computer

One function writes every answer (`LiveRequestWire.putAnswer`), for the thread card, the Inbox, the bot chat and a reply typed
into a notification.

- An option is answered with its value, and with its label only when it has none. The bot chat used to send the label. The
  Droid engine then took the choice for the person's own words, and an MCP form got a word it does not offer. An empty text
  is a value too.
- Only a question that takes several choices (`multiSelect`) sends a list, also when one is chosen. Every other answer is a
  text. The thread card used to send a list for every question. `typed_answer` in `crates/goat2-engine-acp/src/elicitation.rs`
  and the form of OpenCode read a text there, so by the code the agent heard a refusal. Codex takes both.
- A decision goes as `decided` with the id of its option, or as `answered` with words. The thread card, the bot chat and the
  notification used to send `answers`, which `crates/goat2-host-core/src/core/actor/resolve.rs` refuses. Shown with a scratch host
  on 243dad5481. The decision stayed open, nothing was logged and the person saw no message. The Inbox was right already.
- `text` no longer comes along with `answers`. The host told the asking agent the same answer again as a note.
- An agent can ask with a summary and no question. The computer reads `answers` only when the request has questions
  (`actor/resolve.rs`), so such an answer goes as `text`. It also has `answers` with the same words under the id of the request,
  because `mcp/remote_dispatch/ui_control.rs` takes `text` alone for a decision and refuses it for a machine that does not know
  typed decisions yet. A decision in own words stays `text` only, and so does a reply from a notification while its thread is
  not loaded, when the phone cannot tell the two apart. The parsers remember that the question on the card was made from the
  summary. Before, the agent only heard "answered", while the person saw success. The thread card did this on goat2 too.
- A label typed into a notification is sent as the value of its option when exactly one option has that label.
- A question or an option that is not found sends nothing and shows an error. The row number used to be sent.

## The way back

An answer in the log is matched with the values first, then with the labels. The chat shows the label and the letter of that
option, also when the answer came from the Inbox or another device, and the thread's line "Answered questions" shows the label.
Only an answer that fits no option is shown as the person's own words. The outcome is read before the text, so a request that
the host closed with a reason ("the run ended") is shown as withdrawn.

When somebody else answered first, the answer in the log stays. The same answer counts as accepted. Another one stays on the
card, and a message says that the question was already answered.

A refused answer was written below the card of the thread, out of sight. It now stays in view.

## Found on the emulator

- While a chat or thread is open, the item of a question and its request can arrive apart. They became two open questions, and
  an answer to the first went to an id the host does not know. They are one question now, in either order. The request alone
  has its questions as `restartQuestions`, which the thread and the bot chat read too.
- The two parts are joined by item and turn. When the turn of one part is not known, only the same words and options join them,
  because an answer to the wrong request is worse than two cards. An option chosen while only the item is there stays chosen
  when the request arrives and still offers it. The button is off until then.
- An answer that is in the log did not fail, even when the reply to it times out. The host holds the reply back for more than
  40 seconds when the answer starts a turn that asks again at once (seen with the scripted Codex of the test host). Not
  changed in the host.
- The choice survives a rotation. It is gone after the chat was closed and opened again. Nothing is sent by that.

## Tests

`BotQuestionChooseThenSendTest` covers the card. `BotQuestionAnswerTest` (bot chat) and `ThreadAnswerWireTest` (thread and
notification) use the real client and check the parameters of `resolve_request`. The tests for new behaviour failed before the
change. `LiveRequestWireTest` used to expect a list for a single choice, which was part of the fault.

## Checked by hand

On the `goat-dev` emulator with a scratch host and the unmodified app from c16bff2d14d. A scripted agent asked through the real
`goat_ask` and repeated the answer it got.

- A question with only a summary, answered on the thread card, in the bot chat and in the Inbox. Each time the log had
  `text` "Canary" and `answers` {request id: "Canary"}, and the agent got "Answer: Canary".
- An option with a value on the thread card. "Beta", then "Nightly" chosen, then sent. The log had `{"track": "nightly-0"}`.
- A decision with an option in the Inbox. The tap alone logged nothing, the button logged `decided` with the id "wait". A
  decision in own words on the thread card logged `text` only.
- NOT RUN by hand: an answer that somebody else gave first, a choice made before the request arrives, a reply from a
  notification, a failed send. Tests with the real client cover them.

Earlier, on commit 36897c85088.

- Unmodified app, live question in the bot chat. It stands once, in the panel above the composer. Choosing "Beta" and then
  "Nightly" sent nothing. After "Submit answer" the host had `{"track": "Nightly"}`, and the chat showed it as B.
- The question card in the chat, with the panel hidden by a one-line test change that is not in the branch, because the panel
  takes every live question. Option chosen, own answer, Korean and English, light and dark, and the largest text of
  Android. Own words reached the host as text.
- Unmodified app, single choice on the card of a thread. The host had `{"track": "Nightly"}`, where 243dad5481 sent a list.
- On the earlier commits 816c4bc895 and 99feb47f738, a decision by option and by own words.
- Seen on the way: when an engine uses the same item ids again in a later turn, the thread shows the later "Answered
  questions" line above its message, and only the last of the two replies. By reading, goat2 at 926720eed40 does the same. ACP
  agents did this until 004bd930484, so older threads can hold such ids. It gets its own branch,
  `fix/android-item-ids-per-turn`.
- NOT RUN: a rotation by hand. The Compose test covers it.

## Left out

- Files cannot be added to an answer in the bot chat. The computer takes none with an answer today.
- The Inbox offers the options of a decision, and no field for own words.
- Android does not check `decisionFreeText` of an older host.
- NOT RUN: an answer from the thread card to a real OpenCode, Droid or other ACP engine.

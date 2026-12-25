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

## What goes to the computer

- An option is answered with its value, and with its label only when it has none. This is the rule of the Inbox
  (`InboxQuestionOption.answerValue`). The label used to be sent. The Droid engine then took the choice for the person's
  own words, and an MCP form got a word it does not offer.
- A question or an option that is not found sends nothing and shows an error. The row number used to be sent.
- A request with several questions is shown on the card of a thread and answered as a whole. Only its first question used
  to be shown and answered.
- A decision goes as `decided` with the id of its option, or as `answered` with words. The host refuses a decision that
  comes with `answers` (`crates/goat2-host-core/src/core/actor/resolve.rs`), and the card used to send those.

## The way back

An answer in the log is matched with the values first, then with the labels. The card shows the label and the letter of
that option, also when the answer came from the Inbox or another device. Only an answer that fits no option is shown as
the person's own words.

## Tests

`BotQuestionChooseThenSendTest` covers the card. `BotQuestionAnswerTest` drives the bot chat with the real client and checks the
parameters of `resolve_request`. The tests for the new behaviour failed before the change.

## Left out

- Files cannot be added to an answer in the bot chat. The computer takes none with an answer today.
- A single question that takes several choices is answered with one choice on this card.
- The card of a thread sends a decision with `answers` as well (`LiveRequestWire.answers`). Not changed here.
- NOT RUN: the check by hand on the emulator, which another lane is using.

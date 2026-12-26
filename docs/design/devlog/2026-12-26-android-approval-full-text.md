# Android: an approval shows all of what it allows

Branch `fix/android-approval-full-text` on top of `fix/android-item-ids-per-turn` (09ce399bb42), native Android only.

## Why

The computer cuts the summary of an engine's approval at 200 characters and sets no mark (`goat2-host-core` `engine_events.rs`). The whole
command, its folder, the reason, the kind and the offered answers are only in the item of the turn. Android let the request take the place
of the details of its item. A command that ends in `&& rm -rf /tmp/release` lost that end on the card, and Allow stood under it.

## What changed

- An approval keeps the turn and the item it belongs to. Item and request are joined by both, in any order, live and after opening the
  thread again. An item alone is no open request, because the computer takes no answer under the id of an engine.
- A request without its item says so. When its summary has 200 characters or more, the card says that the text may be cut, offers
  only Decline, and reads the item with `get_turn_item` on a tap. Allow comes back with the whole text.
- A short summary without its item can be allowed once. The answer for the whole session is left out, because nobody knows whether the
  engine takes it.
- An older page that brings the item, and a fresh page that begins between the item and its request, both keep the whole text.
- The bot chat, the Inbox, the cards of a worker in its parent thread, an approval typed as a word and a notification follow the same
  rule. The Inbox also treats a text at the 4,000 characters of its list as cut, and offers the way into the thread.
- Computer use has its whole text in the request itself.

## Tests

`ApprovalFullTextTest` runs the real cards of a thread and of the bot chat. `ApprovalFullTextSurfacesTest` covers the Inbox, the cards of a
worker and the buttons of a notification. On the code before the change 16 of the 19 tests of that time failed. The other three show
what was right already (a whole text in the Inbox, computer use, a short approval).

Two older tests had an approval item without its request, which no computer sends. They got the request.

## From the reviews of the two branches below (second commit)

- A search hit names its turn (`thread_search.rs`, `runId`), and the app did not read it. A hit in a later turn that uses an item id again
  opened the reply of the earlier one. The hit now keeps the turn, and `ThreadItemIds.rowOf` finds the row it means after every page. That
  goes for the thread list, the history search, the find of a thread and the bot chat.
- Words typed into a notification while the thread is not loaded: the notification says that it is a question. The answer goes under the id
  of the question when the Inbox lists it, with the value of an option whose label was typed. Otherwise it has the text and "answers"
  under the id of the request. A decision gets no answer from a notification.
- New tests for what had none: the command of the turn that asks in the bot chat, no sending while only the item is here (thread and bot
  chat), and the answer of the log that stays when mine is taken. Each was seen to fail without its guard.

Known: when neither the thread nor the Inbox knows the question, an engine that reads its own question id does not find the answer in either
field. Only a request that is a summary is safe then. The phone cannot see the difference from the notification.

## The rule all apps share (third commit)

The computer will cut at a space near the end and add an ellipsis (361eeb252a), so a length of 200 alone does not find a cut summary.

- A summary may be cut at 200 characters or more, or at 100 or more when it ends with an ellipsis. Characters are code points.
- The context has the whole text when the summary is marked, the context begins with it without its last ellipsis, goes on after it and is
  not cut itself (4,000 characters, or an ellipsis from 2,000 on). Both are compared as they came, before any white space is trimmed. Then
  the context is the text of the card and the cut summary is left out. In every other case both are shown.
- A command whose middle the log left out (`… [N bytes left out] …`) is not whole. It can be loaded like one without its item, and what was
  loaded stays when the log brings the short form again.
- A typed "yes" and a notification do not allow such a request either. The words are those of the web, in all nine languages.

The first commit had a fault: the reply to `get_turn_item` names the item `turnItem` (`command_value_core.rs`), and the app read `item`. Its test
had the same wrong name. Loading the whole request would have failed on every computer.

11 tests failed before this commit, among them a typed "yes" that was sent for a marked summary.

## The cards of a worker (security audit VULN-7, fourth commit)

- The cards of a worker in its parent thread and in the bot chat offer no Allow for a text that is cut at 200 or at 4,000 characters, is
  marked, or lacks its middle. Tests on both real cards show it, and fail when the list does not find the cut. The card of the bot chat now
  refuses by itself too, whatever answers the list holds.
- A missing `responseCapability` stays allowed. No crate of the computer writes that field, neither here nor on goat2. Only the clients read it.
  The app gives its list a value of its own from the state of the request. Refusing without it would block every approval, so the text decides.

## Three holes in the rule, found by the review of the web (sixth commit)

- A cut context means that the text is not whole, also under a short summary such as "Run this script?" and beside a whole item.
- The context was accepted when the text stood anywhere in it, and also from an older computer, whose detail can repeat the start and go on in
  another way. Now only a marked summary at the beginning of the context counts. The Inbox and the cards of a worker show the summary too when
  it is not in the context.
- A typed "yes" for a request that is not whole is sent nowhere, stays in the message box, and the notice says why. In the bot chat it went on
  as a message when chat could not reach the computer of the bot. The line above Send said that it would approve.

The approval card of a live call was only read. It shows the text of the voice request, which the computer shortens to 240 characters and 5 lines,
and it refuses a longer one before it asks (`live_actions/dispatch.rs`, `prepare`). So nothing is cut there, and it was not changed.

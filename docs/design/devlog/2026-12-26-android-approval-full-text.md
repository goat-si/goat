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

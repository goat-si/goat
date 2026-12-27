# Android: an item belongs to its turn

Branch `fix/android-item-ids-per-turn` on top of `fix/android-choose-then-send` (3fe2c556958), native Android only.

## Why

An engine can count its items anew after a restart. A later turn then uses the item ids of an earlier one. The web client and
`crates/goat2-client-core/src/scope.rs` know an item by its turn and its id. Android knew it by the id alone. The later reply took the
place of the earlier one, and on one page the first question got the request and the options of the second.

## What changed

`ThreadItemIds` puts the id of the row into a log line before anything reads it. The first turn that uses an item id keeps it. An item of
any other turn gets `item@turn`, the form that text written live already used. Rows, list keys, details and page merges follow from that
without a change of their own.

- Without a turn on one side, an item means the one that keeps the id. A question and its request are also joined by the same words.
- The log of a thread that starts anew forgets the ids with the rest of its facts.
- The computer is asked for details with its own item id and the turn (`get_turn_item`). A request of an MCP app card has no field for
  the turn, so there the computer decides which item is meant.
- The shared Rust model gets the lines as they came.

## Who repeats ids (by reading)

- ACP engines (Cursor, Grok, Antigravity, Droid and others) did after a restart, until 004bd930484 put a random part into the turn id.
  Older threads can still hold such ids.
- Codex names messages and commands itself with unique ids. Its approvals and forms have `codex:<process generation>:<number>`.
- The web client is right. The iPhone app joins a request with its item by turn, but skips a second reply or tool row with an id that it
  has seen (`LiveGoatCoreClientFeedProjection+CompletedItems.swift`, `seenEntryIDs`). Not changed here.

## Tests

`ItemIdsPerTurnTest` covers a thread and the bot chat, opened and live, an older page that comes later, an open second question on one
page, an answer that is written while an older one has its id, an update within a turn, an entry without a turn and the lookup of details.
The tests for new behaviour failed before the change.

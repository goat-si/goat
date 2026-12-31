# Secret request cards: saved cards

The card in a thread that asks for a password, a code or a payment card.

## Decisions

- **A saved card is picked first and sent with its security code.** The Vault keeps no security code, so the host takes a saved card
  only as `use_saved_card` with the code that the person types. The page sent a plain reference before, which the host refuses for a
  card (`crates/goat2-host-secrets/src/requests/answer.rs`), so a saved card could never be used.
- **Picking a card clears what was typed**, because a typed security code belongs to another card. A second press on the picked card
  brings all fields back.
- **A picked card that the host no longer offers is dropped with its code**, so that the code cannot go out with another card.
- **Only a code of three or four digits can be sent.** The host refuses anything else before it reads the command, and the card would
  wait 15 seconds for a reply.

- **A typed login or card can be saved with `create_vault_item`**, where the host reports `vaultItems`. Saving is off until the person turns
  it on. The command has no field for a security code, and the form says that it is not saved.
- **The value is saved before the request gets it**, as for a single value. A second press after a failed answer does not save it twice.
- **Names of saved items are shown in full**, because two of them can differ only at the end.

## Known limits

- A login or a card for another machine cannot be saved there, because `create_vault_item` cannot name a machine.
- When the Vault is locked, saving is not offered. When it locks after the person turned saving on, the switch stays and the save fails. Turning it off then sends
  without saving, and the switch is gone until the Vault is unlocked. The card does not keep a value to save it later.
- A browser that is not on this computer is offered saving too, because the host reports `vaultItems` to every connection. The host refuses
  it, and the card says to turn saving off.
- A new password for a login that is already saved cannot replace the old one from the card.
- When the reply to a save is lost, the page says to try again, and the next try reports that the item exists.
- A code that the host refuses gets the general message that the request could not be submitted.
- For a card the page says "Multiple accounts are saved for this site" when several cards fit.
- No host sends the reason `sandbox_bypass`. The page still hides the saved items for it, as the native apps do. Taking it out has to
  happen in the contract and in every client at once.
- A short loss of the connection drops the picked card and its code. The person picks again.

## Proof

For picking a saved card, on `ead0c94c8b`, based on goat2 `24641117d7`:

- `typecheck`, the web build with the entry bundle, `check-discipline`, `check:ratchets`, `lint:oxlint`, `check:i18n`, `check:parity`,
  `check:frontend` and the React Compiler check pass.
- 1,449 of 1,450 unit tests of the chat, secret, dock, inbox, request, language, computer use, bot and UI state folders pass.
  `botChatBarePages.test.tsx` failed once in that run. Alone it passes 4 of 4 times, here and on plain goat2.
- An independent review passed. It took the fixes out one at a time, and the test failed for each, except for the link between the note
  and the code field.

For saving a login or a card, on `5f4f2d0f6e`, stacked on `5daaa466b5`:

- The 1,451 unit tests of the same folders, `typecheck`, `check-discipline`, `check:ratchets` and `lint:oxlint` pass.
- `check:i18n`, `check:parity`, `check:frontend`, the React Compiler check and the web build with the entry bundle passed on `6bde91a4d5`. Only a
  test and this file changed after it.
- The tests fail when the short password check, one of the reasons for a refused save, or the rule for a locked Vault is taken out.
- An independent review of `5f4f2d0f6e` passed.

NOT RUN: the full web suite, the packaged app, a live host with a Vault, a paired phone, a screen reader.

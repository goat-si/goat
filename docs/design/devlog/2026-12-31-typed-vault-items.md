# Typed Vault items

The Vault held one raw value per entry, and the site it belongs to stood in an unsealed list. Typed items seal the name, the
site, the kind and the owner's rule together with the value.

## Decisions

- **The sealed item decides, the list only shows.** `managed-secrets.json` repeats the kind, the rule and the hosts for display.
  Every use reads them from the opened record.
- **The site comes with the value.** A site looked up apart from the value can belong to another state of the files, so
  `secret.fetch` compares the URL with the place the opened record names, on every hop of a redirect.
- **An older GOAT cannot rewrite what it does not know.** The first item sets the version in `vault-state.json` to 3, which older
  builds refuse. An item with an unknown field does not open.
- **No rule means "ask every time".** This also holds for secrets that were saved before there were rules. A person has to set
  such a secret to "use without asking" before an agent uses it without a card.
- **A picked item answers like typed text.** A saved login or card becomes the same answer the person would have typed, so one set
  of checks covers both. The person types the security code of a card, because the Vault has no field for it.
- **A use is written down before the value leaves.** If the line in `vault-audit.jsonl` cannot be written, the value stays. The
  lines are a hash chain: a changed or missing line shows, but somebody who can write the file can make the whole chain again.

## Known limits

- Media generation and speech read their own provider key by name, also when an agent starts the generation. The key goes only to
  that provider. "Never share" stops this use, but "ask every time" does not, and it is not written down.
- A value from before typed items is sealed with its site, but its name stands only in the list. Somebody who can change the list
  can swap two such names.
- The history can hold a use that a later check refused, such as a saved card with a mistyped security code.
- A session counts as fenced on macOS only, so the path without a card runs in no test on Linux.
- Putting back a state file from before the first item is not noticed.

## Proof

The rules were broken on purpose, one at a time. The results, the breaks that no test caught and the checks that did not run are in
the pull requests.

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
- **No rule means no card in full access** (owner, 2026-12-31). An agent in a full-access run that a person stands behind uses such
  a secret on its saved site without asking, and the same goes for "use without asking". Every other rule asks or refuses, and so
  does one this build does not know. Outside full access a person approves each request.
- **A picked item answers like typed text.** A saved login or card becomes the same answer the person would have typed, so one set
  of checks covers both. The person types the security code of a card, because the Vault has no field for it.
- **Only the window of this computer and a paired phone may pick a saved item.** A browser that is only signed in to the account
  can type an answer, and sees no saved items.
- **A use is written down before the value leaves.** If the line in `vault-audit.jsonl` cannot be written, the value stays. The
  lines are a hash chain: a changed or missing line shows, but somebody who can write the file can make the whole chain again.

- **A rule makes a raw value a typed item.** Only an item seals its rule, so the value is sealed again as one. A new name or
  description alone changes nothing about the record. A card can never be used without asking.
- **The rule and the history line share one lock.** The rule is read again under the lock that writes the line, so nobody can
  change or delete the entry in between.
- **A lock needs a passphrase.** A locked Vault gives no value until the passphrase is entered. After a wrong one the
  next try waits 1 second, then twice as long each time, up to a minute. The MCP sign-ins, which share its key, go on. With the
  system keychain nothing could unlock it before the next start, so it cannot be locked there.
- **An item can have no rule.** Then nobody has chosen one, as for every raw value. A card always gets one that asks.
- **An older record put back does not loosen a rule.** The sealed generation file repeats the rule of every item, taken from the
  item that was sealed and not from the folder. Of two rules that differ the stricter one counts, and a raw record of an item is
  refused. A looser rule is repeated only once the counter outside the folder has advanced.
- **A page login is compared and saved under one lock.** Two windows can both hear that a login is new. The second save then finds
  the first one and changes nothing, unless the person agreed to replace the password. The answers name no entry, user name or value.
- **Checks and saves of page logins share one limit,** ten at once and then one every six seconds, because both tell whether a
  password is right. Only the window of this computer may send them. A locked Vault answers before the limit counts.
- **A secret in a message stays out of the message.** The host keeps it in memory for 15 minutes and the message carries a ref. It
  works once and only in its own thread, on one site or, without a site, in a desktop or phone app. A plain answer to a request
  can be used in the whole project, so these have a scope of their own. Only the ways that fill a page or an app look that scope
  up. A sign-in to a provider or the secret of a webhook does not, because it would store the value or send it on. Four can wait
  for each thread, apart from the answers.
- **Every window knows whether the Vault is locked.** Host status has `vaultLock` when the Vault can be locked, and goes out again
  after a command that can change it. Reading it finishes no earlier work, because status is built often.
- **An error does not always mean that nothing changed.** When the first rule of a raw value is sealed and the counter cannot
  follow, the rule stays, the owner gets an error and the history has the change. Saving it again completes it.
- **A locked keychain is asked less and less often.** After a locked or busy answer or a cancelled prompt the next try waits
  1 second, then twice as long each time, up to 30 seconds.

## Known limits

- Showing a stored value needs a confirmation on this computer, which no host can ask for yet. The command answers
  `confirmation_required`.

- Media generation and speech read their own provider key by name, also when an agent starts the generation. The key goes only to
  that provider. "Never share" stops this use, but "ask every time" does not, and it is not written down.
- A value from before typed items is sealed with its site, but its name stands only in the list. Somebody who can change the list
  can swap two such names.
- The history can hold a use that a later check refused, such as a saved card with a mistyped security code.
- Putting back a state file from before the first item is not noticed.
- An older record of the same item still brings back its older value, name, site and hosts, under the stricter rule.
- Until the first change with this build no rule is repeated, so an older record put back before that is not noticed.
- A build from before the repeated rules refuses the whole Vault once there is an item in it, the MCP sign-ins included. Nothing
  is lost, and the newer build opens it again.
- After the person unlocks the keychain, a value can stay unavailable for up to 30 seconds.
- Creating a login says when the site already has one with that user name, and changing a password shows whether there was an earlier
  one. Neither counts against the limit. Only the owner's window and own phone can send them.
- User names are compared without regard to case for ASCII letters only.
- A secret of a message is gone after a restart of the host. The same request sent again after its use keeps the value once more,
  under another ref.
- A desktop app fill does not check that the field hides its text. A secret of a message, like a plain answer, that is filled into an
  ordinary text field can then be read in that window.
- Removing a phone does not take back a secret it sent for a message. That ends after its use or 15 minutes.
- When an agent tool saves the first secret of a Vault with a passphrase, open windows learn that it can be locked with the next
  change of host status.

## Proof

The rules were broken on purpose, one at a time. The results, the breaks that no test caught and the checks that did not run are in
the pull requests.

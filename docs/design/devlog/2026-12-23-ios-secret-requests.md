# iOS secret requests and private keys in the composer

## Goal

The native iOS app answers an agent's request for a key, sign-in, one-time code or card on a screen that shows where the
value goes, and keeps a key pasted into a message out of the conversation. This is the iOS part (SV-4A) of the Secret Vault work.

## Baseline

- Base: 2f3c2e15df. goat2 at 4c2f216532 changes nothing under apps/mobile-ios after it.
- Before: one inline form in the thread and another in the Inbox. Neither named the connection or the page address in a
  separate place, and a key pasted into the composer was saved in the draft file and sent as text.

## What changed

- Code: apps/mobile-ios/Sources/Features/Secrets and Sources/Core/RPC/LiveGoatCoreClient+SecretVault.swift, with short
  calls from the composer, the pending request dock and the Inbox.
- Dock card, then a sheet. The sheet separates what GOAT checked (type, site, machine, connection) from what the agent wrote.
  The preview picture never carries the address: the address is text outside it.
- The new wire fields are optional. A directly connected host that sends none of them works as before, and the text says that
  it reported no connection details.
- Input is locked when the connection is unverified, when the check fails, when a machine that used to report stops
  reporting, and when siteOrigin and origin name different sites.
- A saved item is answered by its reference. Its value never reaches the phone.
- A key pasted or added with + or /secret becomes a lock chip. The message carries [secret:NAME]. The value stays in memory
  until two minutes after the thread is left, and is offered only to a request that opens after the message was accepted.
- A typed key stops the send and asks first. The draft file gets the key's name in its place, also while it is being typed.

## Decisions

- The Inbox has no secret fields any more. It opens the thread, so a request locked there has no second way in. Two existing
  Inbox assertions described the old form and were changed for this, on the coordinator's instruction.
- Saving to the machine's vault from the phone stays hidden unless the host sends phoneVaultCreate for that request. After an
  unclear result it is never sent again: the phone looks for the entry by its marker.
- A message with a private key is not queued while the computer is offline, because the key could not wait with it.
- The envelope suite is Ed25519, which the Secure Enclave does not support. The signing key is a Keychain item that needs
  Face ID or Touch ID. Nothing calls it yet: sealing starts when the host accepts envelopes, and until then a route behind a
  hub that claims sealing stays locked.
- The six digit check has no code source on the phone yet, so such a route stays locked and the sheet says why.
- A value goes over the exact connection that was checked. If the machine is reached another way by then, nothing is sent.
  Trust in a hub counts for that hub and that request only, and a hub may not call its own hop protected. The phone tells from
  its own connection whether a hub is in between. Behind one, a report of a protected route gets the same lock and the same
  "Trust hub and unlock" as no report, because the report came through that hub.
- A hub can also show another machine's request as its own, which looks like a direct connection. So hub_forwarded_sealed never
  unlocks while the app does not seal, and hub_web_relayed always needs the trust tap. Machine and hub names come from the
  phone's pairing record. The names inside a report are never shown.
- When sealing is added: the expected machine id must come from the phone's own pairing record, never from the hub, its machine
  list or the offer. A changed id is refused. Until then the app reads only canonicalOrigin from an offer.
- VITE_ and NEXT_PUBLIC_ variables are public by design and are never treated as keys, even with a private key inside.
- The new task screen, the bot chat, Edit message and typed answers to a question ask the same two questions before a key goes out as text. They have no
  chips, so there the key can only be taken out. Draft files keep the key's name in its place.
- Fields for keys leave the content type unset. Only sign-in and one-time code fields name one.

## Verification

- The scanner's timing test found that KEY=value handling read the rest of the text again for each sign. It now decides on
  the first 256 bytes of a value.
- The first code review (Claude Opus 5.6) found three P1s: the new task screen and Edit message sent keys without asking, and
  trust given to one hub carried over to another. All three and its P2s are fixed with regression tests.
- The second review (Claude Opus 5.6, commit 0ba2be50e3) found no P0 or P1. Its five P2s are fixed with tests: a submitted
  task's file copy, a hub that says it can read the value, a corrected key after a save, a review comment that replaced a typed
  key, and typed answers. A key in a notification reply is refused, because a notification cannot ask first. All eight
  P3s are fixed too.
- The third review (Claude Opus 5.6, 0ba2be50e3 to 2acfeab86a) found no P0 or P1. Its four P2s and six P3s are fixed, except that
  the resend after a warning and the pager have no test of their own. A search for other senders found two more: feedback on a
  proposed plan now asks first, and an agent's card refuses a key. These last fixes were not reviewed again.
- Not covered, because the text does not go to an agent as a message or belongs to another lane: pull request and issue
  comments, notes, bot setup, scheduled tasks and the typed reply of a live voice call. A new task draft that could not be
  read is kept as it is, so it may still hold a key.
- A test for a message with only a chip was added after the Android review: the button showed Stop during a run.
- Results, reviews and checks that were not run are in the pull request.

## Note of 2026-12-24

The app seals answers for checked machines now, and the six-digit check has a source. See [the mobile sealing entry](2026-12-24-secret-vault-mobile-sealing.md).

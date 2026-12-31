# W4-C: pay with a saved card from the iPhone

## Goal

The iPhone app does what the Android app does in `2027-01-01-w4c-mobile-saved-cards.md` (pull request #8200). An agent asks for a card, and the person
picks one from the Vault of the computer, types its security code and confirms that it is them.

## Baseline & Audit Evidence

Base `24641117d7`, read from the code. The host needs no change. The app read the offered cards from the reply to `open_secret_intake` and dropped them.

## Decisions

The rules are the ones of Android.

- No card is picked in advance. A picked card leaves one field, the security code. Picking another card or the form clears what was typed.
- Before the answer leaves, the phone asks for Face ID, Touch ID or the passcode. The text names the card, the site and the computer. A phone without a
  passcode cannot use a saved card.
- The connection and the offer are checked before the question and again after it. The answer goes over the connection of the second check. When the
  card is no longer offered or has another name, or the route changed, nothing is sent.
- Only cards that the computer that asks offers itself, over a direct connection and for the site on screen, are listed. A hub never gets a code.
- Names are shown and compared whole. Cards whose names look the same are not listed, and a note says that such a card has to be typed. Names count as
  the same when they differ only in the kind of spaces, in the width of letters or in characters that draw as nothing.
- A check that fails keeps the list and the typed code, because the route is locked until a check succeeds. An older check that ends late does not
  replace the list of a newer one, and an answer never relies on it.
- The close button ends the answer at once. The sheet stays on screen for a moment after the tap, and a check in flight could still have sent.
- A picked card that comes back under another name is dropped with its code.
- The heading of the list is "Saved", as for other saved items on the iPhone. Android says "Choose a card". The iPhone app has its texts in nine
  languages, and the present heading has them all.

## Known limits

- The list shows names. The host sends no last digits, so two cards need different names.
- A card behind a hub has to be typed.
- A name made only of format characters, for example a zero-width space, is dropped when the reply is read. The note does not appear for it.
- Face ID does not show the text of the question. It appears with Touch ID and the passcode. The sheet shows the picked card in full before that.

## Tests

New cases are in `SecretRequestFlowTests` (the question, the second check, the connection of the answer, the code of another card),
`SecretVaultContractTests` (which cards are listed) and `SecretSealingRouteTests` (direct connection, the answer on the wire, no cards behind a hub).
Tests with the same steps were merged and shortened to make room. No check was taken out.

## Review

An independent review of the first version found that an older check could still send, that a tap on the close button did not stop an answer at once, that
a renamed card kept its code, and that a damaged provider was read as the Vault. The second round found that a pick which a newer check had dropped
could still be sent when the card came back before the last check. The same conditions now hold before and after the question. The third round found that two windows of an iPad share the form of a request, so one
could pick the card again or change the code while the other one sent. An answer now ends when the form is not the one of the tap any more, also when the same card was picked again. All of this
is fixed.

## Verification Proofs

- `check-discipline`, `check-ratchets`, `check-native-mobile-ratchets` and `check-surface-parity` passed on Linux.
- NOT RUN: every build and test of the iPhone app. They need a Mac, and no Mac build may run until the Nightly release is finished.

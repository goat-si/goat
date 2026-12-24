# Sealed answers from phones, the six-digit check and 1Password accounts (SV-5)

## Goal

A person answers a secret request on a phone, and the machine in between passes on an envelope that it cannot open. The
phone does that only for a machine whose keys a person has checked. 1Password accounts can be managed in Settings.

## When a phone seals

A machine counts as checked in two ways: the phone's camera scanned the code on its screen, or a person compared six
digits on both screens. Data from the GOAT account never counts, and neither does a pasted link. Records from before
this change start unchecked.

| Way to the machine | What the phone does |
|---|---|
| Behind a hub, checked, offer passes the check | Seals and signs the answer. Saved items, op:// references and "Save to vault" are hidden |
| Behind a hub, not checked | Keeps "Trust hub and unlock", and offers the six digits or a scan |
| Behind a hub, checked, no offer | Keeps "Trust hub and unlock", and offers to register the phone's key at the hub |
| Behind a hub, checked, offer fails the check | Stays locked |
| Direct | Sends the plain answer inside the Pen session, as before |

The machine is looked up by its exact environment id. It must be another record, another node and another key than the
hub. The check of the pin and of the offer runs in Rust (goat2-client-ffi, secret_seal_ffi.rs), and its test compares
offer, device, ciphertext and signature bytes with secret_seal/vector_v1.json.

## The six digits

The host sends a commitment to its number before it sees the phone's number, so neither side can search for matching
digits. The digits cover both keys of the machine and the key of the phone. A run lasts two minutes and takes one number
from the phone. A phone gets three runs in ten minutes, a machine six. The digits appear only in a window that is proven
to be on that computer. The person answers on the phone, because only the phone stores the result.

## Deleting what a removed phone sent

Removing a phone or machine now deletes its unused answers at once. That covers sealed answers and the plain ones that
both apps send on a direct connection or through a trusted hub. The host writes the authenticated sender into the same
record before it stores the value, and refuses the answer when it cannot. If the removal cannot be written down or the
deletion fails, the scope stays blocked and both are tried again after 1, 5, 30 and 60 seconds, then every 5 minutes. An answer that is being stored while its
phone is removed is deleted as well.

## 1Password accounts

secret_providers lists, sets, removes and tests the accounts in secret-providers.json. Entries of other kinds stay as they
are, a damaged file is never overwritten, and an edit from an older list is refused. A test asks op for the default vault
or the list of vaults and reads no item. An edit counts for the next read, without a restart. Settings on the web and in
both apps, the request card and the add-secret dialog use the list. The provider name "1password", which clients sent
before, means the only account when no entry has that name.

It works for this computer's window, a paired phone with owner trust, and a linked machine with
ui_remote_settings.secret_providers/1. Agent runs and browsers elsewhere are refused.

## Mixed versions

A hub with an older target reports the route without an offer, so the phone can still ask whether the hub is trusted. A
sealed answer is never sent to such a target.

## Known limits

- A hub can hold back the offer. The phone then shows the trust button and says that the hub can read the answer.
- A hub can send an answer of its own, because the target accepts a phone's key on the hub's word.
- A hub can show a request of another machine as its own. The phone then has a direct session with the hub and sends the
  value inside it. The card shows the name that the person confirmed for the machine that gets the value.
- Text in Swift and Kotlin text fields cannot be wiped. The bytes that get sealed are.
- Phones of a hub go with that hub. Removing a phone on its hub does not delete what it sent to another machine through
  that hub, because the hub does not tell that machine. Such a value ends after 24 hours, or when the hub is removed.
- A row stays open after its value was used. When the Pen session of a machine ends and does not come back, a project that
  took an answer through a hub in the last 25 hours gives no secret to agents until then. That was so for sealed answers.
- A phone that pairs again gets a new device id, so stored answers of the old pairing are deleted.
- A sealed answer without a clear reply is not sent again. The person declines, and the agent asks again.
- On Android, a checked computer with really changed keys has to be paired again in Settings.
- 1Password documents no failure texts for op. Only a clear match gives "signed out" or "vault not found".

## Review

An independent review by Claude Opus 5.6 passed at ee3742def2 with no P0 or P1. Its P2 and three P3 are fixed with tests
where behaviour changed: a removal that the ledger could not take was never tried again, a hub with the key of the target
was refused on iOS only, and Android let the person answer again after a refusal that a hub can write itself.

A second review by Claude Opus 5.6 failed the lane after the merges, with one P1: only sealed answers were on record,
and the apps send plain ones on a direct connection, so removing a phone deleted nothing. The test had used a frame that
no app sends. Two tests now send the plain frame over a phone connection, and both failed before the fix.

The second look at that fix failed too, with one P1: GOAT web of the same account is in no phone list, so its answers were
refused. It also found that a late answer could put the first one at risk. Both are fixed with tests that failed before.
That was the last of the two rounds, so nobody else has read this last fix.

## Verification

- Rust: the tests for discard, the check, the accounts, the start path and the older target failed before their change or
  were written with it. The pull request lists the runs on its head.
- iOS without the Rust core, iOS code with the Rust core on macOS, and Android unit tests: see the pull request.

NOT RUN: op with a real account. The iOS app with the real Rust core on a simulator or device. Face ID, fingerprint and
camera on a device. A paired phone against two linked hosts.

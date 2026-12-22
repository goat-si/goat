# iOS: recover from launch, notes and outbox failures without a restart

## Goal

The native iOS app leaves these states on its own, without being force-quit:

- Saved computers missing after a failed Keychain read at launch (SL-04)
- A dead client after the databases failed to open at launch (SL-05)
- A note that stays "still syncing" after its request is gone (SL-06)
- A message queued while connected that waits for the next reconnect (SL-01, part 1)

Two requests that no GOAT 2 host can answer are no longer sent: using a reset credit (defect D), and notes of a
computer reached through a hub (defect E).

## Baseline & Audit Evidence

- Base: ecf48e4289, 2026-12-22. SL-01 to SL-06 were reported by the stuck-state audit, D and E by lane iOS-B23-L6.
- Observed: the first 14 tests, written before the fix against the API of the base, gave 13 failures there. The 14th
  checks that nothing is sent while offline. The committed test file also uses new API and does not compile on the base.
- Observed: no host crate at the base handles `provider.consumeResetCredit` or `notes.*`, or defines a capability for them.

## Decisions

- A failed Keychain read leaves the list "unknown". It is read again on return to the foreground and on refresh.
  Computers paired in the meantime are kept and saved with the restored ones.
- A failed database open is not kept. The next call opens the databases again.
- A note is in flight only while someone holds its delivery gate. The conflict screen now holds it too. A drain clears
  every mark that nobody holds and leaves running sends alone. React Native can clear a whole host because all its sends
  go through one flush.
- Saving a note while the conflict screen sends it now waits and continues on the new revision. Before, the save gave up.
- The first Discard on a draft with a leftover mark clears the mark and asks again. The second one discards.
- D and E read `hello.capabilities` of `phone_hello`: `provider.consumeResetCredit` and `notes.remotePeer`
  (names chosen by the Build 23 coordinator). A host that adds a handler must advertise the matching name.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| goat2_ios_b23_l9_stuck_latches | iOS-B23-L9 | this entry | code at a361eedc5a, 2026-12-22 |

## Verification Proofs

- `swift build -Xswiftc -warnings-as-errors`: clean at 97299f2c99.
- `swift test --filter Build23StuckLatchesTests`: 26 of 26 at a361eedc5a, linked with the macOS slice of the Rust core.
  One of them runs only with the core and uses the real notes store.
- Simulator build of the `GoatMobileiOS` scheme without the Rust core: succeeded at a361eedc5a.
- Full macOS suite, failing XCTest tests: 67 on the base, 69 at 97299f2c99. Four of the six new ones need updated test setups.
  The other two passed six repeats.
- Trial merge of a361eedc5a with iOS-B23-L6 (cb6a9e5388) and L7 (8372824099) plus those setups: 4564 tests run, 3 failures,
  all in GenUI tests that iOS-B23-L4 reports as fixed on its branch. L5 was not part of this merge.
- Independent review: round 1 failed on the `editQueuedMessage` P1 below, round 2 passed at 7f932e0c30. Only this entry changed
  after that.
- NOT RUN: a Simulator build with the Rust core, because the iOS Rust targets are not installed on the build machine.
- NOT RUN: Keychain failure, database failure or note revocation on a simulator or phone.

## Open Gaps

- P1, owned by iOS-B23-L5 (fix committed there as 34f0774034): `editQueuedMessage` can lose a waiting message that was already
  attempted. SL-01 makes this easier to reach, so both must land together.
- SL-04 needs iOS-B23-L7, which guards the saved list in `NativePairedMachineStore`. Without it, a pairing after the Keychain
  recovers and before a retry still overwrites the saved list.
- P2: on the first launch after the upgrade no native list exists yet, and L7's guard lets a save through. Calling
  `retryMachineHydrationIfNeeded()` first in `persistMachinesSnapshot()` closes this for a failed Keychain read. The line is in
  the integration patch.
- Test setups for `Build22NotesP0AndParityTests` and `LiveWave2AThreadPerfAndParityTests` are in the integration patch, not on
  this branch.
- Owned by iOS-B23-L1: `LiveGoatCoreClient+Usage.swift` must pass `supportsResetCredits`. Until then reset credits stay off even
  on a host that supports them.
- P2: a failed read of the older app's local catalog still counts as "no computers" and is not retried. Adding
  `catalog_v2_error` to `needsRetry` would retry it.
- P3: the app has no message for "saved computers could not be read yet".

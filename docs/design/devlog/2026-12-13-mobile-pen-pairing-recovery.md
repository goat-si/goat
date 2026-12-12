# Recover mobile Pen pairings across app launches

The iOS reports #5713 and #5691 used nightly `41e5670357fa`. The fix
branch is based on `868bcae59b7c`.

- `apps/mobile/src/connection/penPairing.ts` enumerates attempts with a saved
  post-202 record. The pairing sheet in
  `apps/mobile/src/features/connection/ConnectionsNewRouteScreen.tsx` offers
  resume and discard, and keeps an older key for that node out of the paired
  list while the replacement is pending. Resume checks the saved attempt
  with its existing key through the protocol's probe flow.
- `apps/mobile/src/connection/catalog-store.ts` restores complete Pen targets
  from the secure store when local catalog metadata is missing. The rebuilt
  targets retain the original environment IDs, labels, and phone key references.
  A saved local catalog remains authoritative on later launches.
- The existing Pair screen tests were split at the Pen flow to bring both
  authored files below the 1,000-line limit.
- Review fixes at `9b845cc99b`, `a3b8f57d3d`, and `6c134a5c5a` cover an
  interruption after the approved key is promoted, forgetting a Pen connection
  before reinstall, and resuming the specific machine from a fresh scan.
- Follow-up review fixes at `76a0813252` and `dd793d5353` keep the scanned
  machine selected through timeouts and clear learned direct addresses before
  deleting the secure record needed to find them.

## Verification

- Focused Linux verification passed 104 tests across pairing, storage,
  the Pair screen, catalogs, and mobile colour coverage. The screen
  regressions include resuming after a confirmation timeout and explicitly
  discarding a stored attempt without dialing.
- Mobile TypeScript typecheck passed.
- The pre-review mobile suite passed 9,761 tests, with one skipped.
  After review, the focused mobile suite passed 124 tests, the Pen Protocol
  suite passed 465, and the Release React Compiler project passed all 43
  Pair screen tests. Pen Protocol typecheck passed.
- The follow-up focused suite passed 129 tests, including address cleanup
  ordering and retry/discard with two saved attempts.
- NOT RUN: the paired iOS Release Hermes build and GOAT Phone Use screenshot.
  The Linux VM has no Xcode simulator.

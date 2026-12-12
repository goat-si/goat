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

## Verification

- Focused Linux verification passed 104 tests across pairing, storage,
  the Pair screen, catalogs, and mobile colour coverage. The screen
  regressions include resuming after a confirmation timeout and explicitly
  discarding a stored attempt without dialing.
- Mobile TypeScript typecheck passed.
- NOT RUN: the paired iOS Release Hermes build and GOAT Phone Use screenshot.
  The Linux VM has no Xcode simulator.

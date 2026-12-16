# Windows hot-log replacement

## Baseline and plan

On native Windows MSVC and NTFS, `origin/goat2` at
`413e24d5c4aa902357d3a742742f0ebc4dc72083` includes #6131.
The locked host-bot archive test failed at
`crates/goat2-host-bot/src/bot/auto_hub/archive/tests.rs:243` with a poisoned
compaction swap and OS error 5. Both new cold-storage tests reproduced it
before the production change. The focused baseline had 11 cold-storage,
7 compaction, 7 checked-recovery and 2 write-gate failures.

The plan was to preserve the checked source identity through copying, close
all handles before replacement and prove both normal sealing and recovery
from a reader that denies delete sharing. GOAT 1 at `bd37d35b333b` used SQL
in `apps/server/src/persistence/OrchestrationEventStore.ts:494`. The JSONL
swap is specific to GOAT 2.

## Audit and change

Under `crates/goat2-thread-store/src/`, both live compaction and interrupted
seal recovery now transfer the checked file to `segment::rewrite_hot`.
The slot lock fences writer eviction, copying, the final identity check,
rename and publication of the new identity. Paging releases the hot file
before unlocking. On Windows, unlocked search snapshots drain before a
swap or folder move. Search never reacquires the slot while holding a snapshot.

If Windows denies replacement, the store verifies the original identity,
length, epoch and tail before discarding the redundant segment. An unlink
failure leaves the overlap for startup recovery. Cold maintenance reports
the skipped seal and allows retry. An uncertain swap still poisons the slot.

Segment and blob pack partials already close before publication. The old
pack reader leaves scope before repacking, and blob reads hold the slot.
The atomic write, backup, staged restore and trash paths also release
their destination or staging handles before rename. No format change.

## Native verification

The four focused integration targets passed 51 tests with zero failures,
including replacement with a cached writer and the denied swap followed
by append, successful retry, restart and checked recovery.

On `goat/dfa24ebc` the implementation is `c9020f51b2fd04cf0c47d80ae1c21d49397a56e4`.
The locked store suite passed 445 tests with two timing benchmarks ignored.
The archive filter changed from OS error 5 to one pass. The branch then
incorporated `9736705393ae705cc914a2c62d8a356cc42bcca7` including #6139,
which changed the archive suite. The combined code is
`3d8f346fb3f1901695d1ae51b3dc32fc340aafbd`.

Observed on the combined code on Windows NTFS

- `cargo test --locked -p goat2-thread-store` passed 445, failed 0, ignored 2.
- `cargo test --locked -p goat2-host-bot receipts_attachments_queue_claims_and_bound_timers_survive_two_moves`
  ran the named test three times in separate invocations. All three passed.
- `cargo test --locked -p goat2-host-bot` passed 321, failed 0, ignored 0.
- `pnpm check:ratchets` passed on 12,177 source files.
- `cargo fmt --all -- --check` exceeded the Windows command-line limit
  (OS error 206). `cargo fmt -p <package> -- --check` passed for each of
  the 67 workspace packages enumerated by Cargo metadata.
- `python scripts/check-layers.py --manifests` found zero violations in 67 crates.
- `node scripts/check-discipline.ts origin/goat2 HEAD` and
  `git diff --check origin/goat2 HEAD` passed.

NOT RUN: Release CI and non-Windows suites. This branch is for a Ready PR
without opt-in labels or merge. The PR records the final Clippy and exact-head
review results.

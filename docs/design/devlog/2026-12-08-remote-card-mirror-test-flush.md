# Remote card mirror: capacity-1 test race

Full CI run 48013824614 failed
`remote_card_mirror::tests::after_a_dropped_change_no_later_delta_moves_the_disk_cursor_until_a_snapshot`
(`crates/goat2-host-mesh/src/remote_card_mirror.rs`) with cursor `Some(300)` where `Some(301)` was expected.

## Cause

The test's writer has a queue of one place. Its last step enqueued `snapshot(300)` and `delta(301)` back to back. When
the writer thread had not yet taken the snapshot off the queue (likely under CI load), the delta's `try_send` found the
queue full, the delta was dropped by design, and the cursor stayed at 300. The production code behaved correctly; only
the test raced.

## Fix

`writer.flush()` between the two enqueues, so the queue is empty when the delta is sent.

## Audit of the other tests in the file

- Same test, deltas 5 and 6: sent while the writer is parked on an empty queue, so 5 always fits and 6 is always
  dropped. Deterministic and intended.
- `a_purge_never_waits_and_a_change_queued_before_it_does_not_write_the_machine_back`: delta 5 is sent while parked;
  detach and purge go through the lifecycle lane, never through the full channel. Deterministic.
- `stale_stream_is_purged_and_ignored_until_snapshot`: uses the default 4096-place queue. No race.

## Verification

See the PR body for the exact commands and results on the pinned head.

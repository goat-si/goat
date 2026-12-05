# goat2_checkpoint_deleted_thread

Branch \`goat2_checkpoint_deleted_thread\` (Windows lane, coordinator decision). Checkpoint writes and
restores must never recreate a deleted thread's folder or cross a thread delete.

| Round | Head | Result |
|---|---|---|
| implementation | 6e32293c969 | checkpoint index/revert writes use a non-recursive create; restore refuses with ThreadGone |
| R1 fixes | b799a196517 | per-thread checkpoint lifecycle guard (\`begin_thread_delete\`) taken by hard and receipt deletes; per-operation life (generation) checked before every index/marker write, seal and restore; check_idle answers thread_not_found |
| review round 2 | b799a196517 | CHANGES (three P1, one P2); parked, awaiting a coordinator decision |
| decision (b), 2026-12-05 | goat2_checkpoint_deleted_thread_r0 | land the implementation fix only (6e32293c969 merged with goat2); the lifecycle races move to their own slice (P1 backlog: Checkpoint/thread lifecycle races); b799a196517 stays as the reference |

## Open after review round 2

Reviewer thr_88f9 (lidge); full text in its report_result. Each fix below is the smallest one the
review suggested.

1. **P1: a queued seal's checkpoint is lost.** The guard moves the thread's generation on even when the
   delete fails before it commits. A soft-delete snapshot can also capture a pending seal that the
   generation bump then invalidates. Either way a queued seal is dropped
   (\`checkpoint/mod.rs:179-186\`, \`:1327-1334\`; \`thread_actions/mod.rs:1867\`, \`:1883-1890\`, \`:1998-2000\`).
   Smallest fix: bump the generation only when the delete committed (the guard's caller reports
   success, e.g. \`guard.committed()\`; drop without it only clears \`deleting\`). Before the receipt
   snapshot, wait for or settle the thread's pending seal while holding the guard, so the snapshot
   holds a finished seal or none.
2. **P1: a restore captures its life too late.** \`restore_ref\` reads the life only after the
   \`revert_checkpoint\` command has read the card and awaited the cwd/probe work. A delete plus a same-id
   recreate in that window lets the stale restore rewrite the new thread's workspace
   (\`core/commands.rs:5241-5246\`, \`:5282-5287\`, \`:5413-5426\`). Smallest fix: take the life in the
   command, at the card read, and pass it into \`restore_checkpoint_checked\` / \`undo_restore_checked\`
   (or check the card's identity, \`created_at\`/epoch, inside \`check_idle\` under the locks).
3. **P1: the receipt-restore rollback deletes without the guard.** The synthetic receipt fallback
   publishes the card and then rolls back with an unguarded \`delete_published\` while a restore may be
   running (\`thread_actions/mod.rs:2611-2621\`). Smallest fix: take \`begin_thread_delete\` around that
   rollback (or route every \`delete_published\` through one guarded helper).
4. **P2: unbounded waits in tests.** The barrier and join waits in
   \`core/checkpoint_delete_tests.rs\` and \`checkpoint/tests.rs:3514+\` are unbounded. Smallest fix: wrap
   each \`entered\`, task join and \`settled\` wait in a bounded \`tokio::time::timeout\` (e.g. 10 s) that
   fails with a message.


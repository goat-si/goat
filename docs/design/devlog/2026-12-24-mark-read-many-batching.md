# mark_read_many: batched read marks

## Goal

Mark all read on N threads costs one command per machine instead of N. The owning host takes the attention lock once,
writes `ui-state.json` once and publishes one card update. A thread that is gone fails alone. Older hosts and older
machines keep working through single `mark_read`.

Class: contracts, mesh/Pen, host core (full review). Base: goat2 at 0c1534da02, with goat2 b0c18a7b07 merged in
(78ad58dc20).

## Baseline & Audit Evidence

Inferred from reading code at 0c1534da02 unless marked observed.

- Each `mark_read` takes the command lock, takes the attention lock, and publishes its own `CardUpdate::Refreshed`
  (crates/goat2-host-core/src/bot/commands.rs:672, crates/goat2-host-core/src/core/host_threads.rs:295).
- The attention writer already waits after the first dirty mark and then writes once, so N marks in one batch are one
  write (crates/goat2-host-core/src/bot/attention.rs, `start`).
- `Host::set_parent`-style moves hold the parent's publish lock while `append_decided` takes the child's
  (crates/goat2-host-core/src/core/host_publish.rs:52). Waiting for many publish locks at once can therefore deadlock.
- `cards_changed` is sent only on a connection that sent `set_push`, with at most 256 cards
  (crates/goat2-contracts/src/push.rs:34). The web client sends `set_push` with 100 ms.
- Web sends remote marks one per thread, four at a time across all machines (apps/web/src/threads/remoteReadSync.ts:15).
  Local marks go one after another (packages/goat2-client/runtime/state/threadListPriority.ts, `markPriorityRead`).
- Android and iOS loop over single `mark_read` (LiveThreadsAndFleetClients.kt `markThreadsRead`, ThreadsViewModel.swift
  `runPriorityRead`, LiveGoatCoreClient+ThreadList.swift `markAllThreadsRead`).

## Decisions

1. **Frame.** `mark_read_many { reqId, clientRequestId, machine?, entries: [{ threadId, seq }] }` with 1 to 500 entries
   (`MARK_READ_MANY_MAX`). Zero or more than 500 is refused when the frame is read and marks nothing. A repeated
   thread keeps its highest seq.
2. **Result.** `CommandValue.markReadMany { failed: [{ threadId, code, reason }] }`. The command is ok when it ran. A
   thread absent from `failed` was accepted.
3. **Capabilities.** `host_status.markReadMany` for this host, including forwarding a frame that names a machine.
   `ui_thread_control.mark_read_many/1` between machines.
4. **Older machine.** The person's host answers `remote_outdated` before it sends anything. The client then sends single
   `mark_read` to that machine and does not try the batch there again in this session. The fallback lives in the client
   because it already bounds how many single marks are on the way and retries them. The refused batch is remembered
   apart from the machines that take no remote read marks at all, so single marks still go there. An ok answer without
   `markReadMany` is an unknown outcome and never counts as marked.
5. **Command lock.** `mark_read_many` runs off the command lock (runs_off_the_command_lock): marks only move forward and
   the attention lock orders them. A cold unread scan of many threads then never blocks other commands. Receipts and
   in-flight dedupe still apply. A deletion can now overlap a mark, so the cards are read again after marking: a thread
   that is gone is forgotten and reported in `failed`.
6. **Publishing.** New `CardUpdate::RefreshedMany`. Every accepted thread is first recorded as refreshed, so a
   subscriber that was away gets it when it resumes. The unread cache is warmed without a publish lock. Then each
   thread's publish lock is taken with try_lock only, all cards are read and one update is sent while the locks are
   held, so a refresh never follows a deletion. A thread whose lock is busy, or whose unread state would need
   a log scan, is published alone after the others are released. Nothing waits for a lock while holding one.
7. **Consumers.** `CardUpdate::refreshed()` gives the cards of either variant. Every consumer that reads `Refreshed`
   handles the batch: cards feed, inbox feed, fleet counters and live heads, bot watchdog, proactive deadlines, thread
   event trigger, scheduler run watch, ask expiry. pr_sync keeps ignoring refreshes.
8. **Wire frames.** On a coalescing connection the batch goes out as `cards_changed`, so 500 cards are two frames (the
   256-card contract limit stays). Other connections, including machine links, keep getting `card_changed` per card.
9. **Clients.** packages/goat2-client/src/readMarks.ts splits at 500, reads the per-thread result and falls back to single
   marks. Web marks for this host go through apps/web/src/threads/markThreadsRead.ts, which #7271 made the one sender. It
   calls sendReadMarks, so the visitMany path and markManyRead.ts this branch had before the merge are gone. All single
   marks of a fallback are sent at once, because a mark held back would be lost when the page closes. remoteReadSync
   counts commands on the way instead of threads and keeps one batch per machine, so later reads collect. Android
   (ThreadReadMarks.kt) and iOS (LiveGoatCoreClient+ReadMarks.swift) batch per host connection and machine with the same
   fallback and per-thread rollback.
10. **No mark_launcher_read.** Clients already expand folded children into entries, so a second scope would add a
    contract without a caller.
11. **host-core lines.** The base is already over its limit (88,042 of 88,000). Single `mark_read` becomes a batch of one,
    the state logic goes to goat2-host-ports, and ui_control.rs computes its machine label once instead of 15 times with
    the same messages. The branch was at 87,999 before the merge and is at 87,137 after it (goat2 moved code out too).
12. **Dismissals.** Each marked thread sends one notification dismissal. The channel grew from 256 to 1000 entries, two
    full batches, so a slow connection does not lose any. The badge is counted once per batch.

## Plan audit

One independent audit (Opus 5.6, high) of the first plan: 0 P0, 2 P1, 9 P2. P1: lost dismissals above 256 threads
(decision 12) and web send loops that never form a batch (decision 9). The P2s are in decisions 4, 5, 6, 9 and 12 and in
the mobile method tables, except one: writing `ui-state.json` before the answer. The task asks to keep the 500 ms
delayed write, so a crash within that time still loses marks already answered, as single `mark_read` does today.

## Code review

One independent review (Opus 5.6, high) of 78ad58dc20: 0 P0, 1 P1, 2 P2, 5 P3. All are fixed.

- P1: on Android and iOS an older machine never got single marks. The native client passes on a refusal's code without its
  reason, so remote_outdated arrives as failed_precondition, which neither app took as a refused batch. The tests now use
  that code.
- P2: generated contract files were stale. Android published the thread list once per marked thread and now does so once
  per batch.
- P3: a test for a thread deleted while it is marked, a full app test with the batch on, request keys scoped to the sending
  peer, a 40 s wait for remote batches (the host waits 30 s for the machine), and iOS sends a batch again when the
  outbound queue is full.

## Tests

- Contracts: fixture round trip, 0 and 501 entries refused, unknown fields refused.
- Host: 500 threads plus one missing give one `RefreshedMany`, one `ui-state.json` write and one entry in `failed`.
- Host: a batch racing a deletion sends nothing after the removal. A held publish lock neither blocks nor loses its card.
- Cards feed: a coalescing connection gets 256 + 244 cards in two `cards_changed`. A plain one gets `card_changed` each.
- Pen 2: one RPC for a machine with the capability. None sent to a machine without it, which answers `remote_outdated`.
- Clients: one command per machine, split at 500, partial failure, own host without the flag, older machine fallback.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| goat/10ac668a | Perf lane 3 | all of the above | 78ad58dc20 in Rust test and code review (2026-12-24) |

## Verification Proofs

| Part | Commit | Result |
|---|---|---|
| Client and web typecheck | 78ad58dc20 | pass |
| Web unit tests, src/threads, src/sidebar and src/host | 78ad58dc20 | 222 files, 1451 passed, 1 skipped |
| readMarks.test.ts | 78ad58dc20 | 6 passed |
| check:ratchets, check:parity, check-discipline | 78ad58dc20 | pass |
| Android previewDebug unit tests | bdfe497d64 | 5289 and 732 tests, 0 failed, 23 skipped |
| iOS build with warnings as errors, unit tests, simulator compile (Xcode 27.0) | dca1fa02e4 | builds pass, 1 of 6710 XCTests fails |
| Rust workspace check, contracts, host-ports, host-kit, host-peer, client-core, host-core | 7c95a356ae plus the ErrorCode import fix | pass |

- The failing iOS test is HostMarksRenderTests.testThreadRowsInTheComputersArrangement. It fails the same way on
  0c1534da02.
- The TypeScript rows ran on the merged tree just before the commit. Only the Rust import fix in read_marks.rs came after.
- Observed: scripts/disk-preflight.sh exits 1 on the lane machine because kache and the OpenSSL headers are missing (free
  space is fine). `pnpm install` and under a minute of `cargo check` ran past that refusal by mistake. The check was
  stopped and its target folder deleted. Rust builds run on a build machine that passes the preflight.
- NOT RUN: Rust tests, Clippy and rustfmt on 78ad58dc20 (in progress).
- Android and iOS were not run again after the merge. It brought no change under apps/mobile-android, apps/mobile-ios or
  crates/goat2-client-core.
- NOT RUN: web browser tests (no Chromium on the lane machine), iOS on Xcode 27.2 (CI).

## Open Gaps

- Machine links still carry one `card_changed` per card.
- Marks answered less than 500 ms before a crash are lost (see Plan audit).
- The reply cache keeps the full arguments of a batch, as for every other command.

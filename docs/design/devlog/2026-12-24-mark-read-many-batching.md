# mark_read_many: batched read marks

## Goal

Mark all read on N threads costs one command per machine instead of N. The owning host takes the attention lock once,
writes `ui-state.json` once and publishes one card update. A thread that is gone fails alone. Older hosts and older
machines keep working through single `mark_read`.

Class: contracts, mesh/Pen, host core (full review). Base: goat2 at 0c1534da02, with goat2 b0c18a7b07 merged in
(78ad58dc20), then 2dabcb1fe3 (972622f812), bd6059e164 (d34aff69cc) and aa43d2b51b (51e8bc0e58).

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
   counts commands on the way instead of threads and keeps one batch per machine, so later reads collect. The
   phones batch inside noteReads, which #7319 added and which records at the tap what each card on screen showed.
   Android (ThreadReadMarks.kt) and iOS (LiveGoatCoreClient+ReadMarks.swift) make one request per host connection and
   machine, fall back the same way, and name the threads that failed so only their rows come back.
10. **No mark_launcher_read.** Clients already expand folded children into entries, so a second scope would add a
    contract without a caller.
11. **host-core lines.** The base is already over its limit (88,042 of 88,000). Single `mark_read` becomes a batch of one,
    the state logic goes to goat2-host-ports, and ui_control.rs computes its machine label once instead of 15 times with
    the same messages. The branch was at 87,999 before the first merge and is at 87,225 after
    the last one (goat2 moved code out too).
12. **Dismissals.** Each marked thread sends one notification dismissal. The channel grew from 256 to 1000 entries, two
    full batches, so a slow connection does not lose any. The badge is counted once per batch.

## Plan audit

One independent audit (Opus 5.6, high) of the first plan: 0 P0, 2 P1, 9 P2. P1: lost dismissals above 256 threads
(decision 12) and web send loops that never form a batch (decision 9). The P2s are in decisions 4, 5, 6, 9 and 12 and in
the mobile method tables, except one: writing `ui-state.json` before the answer. The task asks to keep the 500 ms
delayed write, so a crash within that time still loses marks already answered, as single `mark_read` does today.

## Code review

Round 1 (independent, Opus 5.6, high) of 78ad58dc20: 0 P0, 1 P1, 2 P2, 5 P3. All are fixed.

- P1: on Android and iOS an older machine never got single marks. The native client passes on a refusal's code without its
  reason, so remote_outdated arrives as failed_precondition, which neither app took as a refused batch. The tests now use
  that code.
- P2: generated contract files were stale. Android published the thread list once per marked thread and now does so once
  per batch.
- P3: a test for a thread deleted while it is marked, a full app test with the batch on, request keys scoped to the sending
  peer, a 40 s wait for remote batches (the host waits 30 s for the machine), and iOS sends a batch again when the
  outbound queue is full.

Round 2 (independent, Opus 5.6, high) of 51e8bc0e58 covered the rewritten phone code and the merges: 0 P0, 0 P1, 0 P2,
4 P3. The P3s are in Open Gaps.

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
| goat/10ac668a | Perf lane 3 | all of the above | 51e8bc0e58 plus this devlog |

## Verification Proofs

| Part | Commit | Result |
|---|---|---|
| Client and web typecheck, check:ratchets, check:parity, check-discipline | 51e8bc0e58 | pass |
| goat2-client tests | 51e8bc0e58 | 4197 passed |
| Web unit tests, src/threads, src/sidebar and src/host | 51e8bc0e58 | 1498 passed, 1 failed, 1 skipped |
| Web unit tests, whole project | d34aff69cc | 11405 passed, 7 failed, 3 skipped |
| iOS build with warnings as errors, Simulator compile, iOS ratchets (Xcode 27.0) | 51e8bc0e58 | pass |
| iOS unit tests | 51e8bc0e58 | XCTest 6887 passed, 1 failed, 92 skipped. Swift Testing 904 passed |
| Android previewDebug unit tests, Android ratchets | 51e8bc0e58 | 6114 passed, 0 failed, 25 skipped |
| Clippy, rustfmt | 51e8bc0e58 | pass |
| contracts, host-peer, host-ws, host-ports, client-core | 51e8bc0e58 | 3510 passed, 2 failed, 1 ignored |
| goat2-host mark_read_many, remote_dispatch_pen2, admission | 51e8bc0e58 | 174 passed |
| host-core, host-scheduler | d34aff69cc, 972622f812 | pass |
| host-kit, host-bot, in a run of eight crates | 9436ae3d55 | 4251 passed, 2 failed, 3 ignored |

- The 2 client-core failures are golden_contract_fixtures_client_frame_and_host_frame_all_parse_and_classify and
  exhaustive_client_frame_contract_parity_across_all_344_variants. Both name delete_finished_threads, which #7312 added to
  goat2-contracts and not to the tables in goat2-client-core. goat2 aa43d2b51b has the same gap in its source. The tests
  were not run there.
- The 7 web failures are in developerSettings, failedMarks, ProofTimelineCard and liveVoiceV2. The same 7 fail on goat2
  bd6059e164 on the same machine. The one at 51e8bc0e58 is failedMarks.
- The iOS failure is HostMarksRenderTests.testThreadRowsInTheComputersArrangement. It also fails on goat2 b0c18a7b07.
- LiveTF5iOSPerfOptTests.testStalledBotHydrationRPCDoesNotBlockWorkspaceSnapshotBeyondGraceWindow failed once in five
  whole runs with this change and passed alone. It did not fail on goat2, so its cause is not proven.
- Three Hub tests in goat2-host-bot each failed once in two suite runs. auto_hub_idle_passes_send_no_heartbeats and
  issue_6394_sleeps_not_auto_promoted_and_voters_demote_and_repromote also fail at times on b0c18a7b07.
  clean_6212_last_replica_allows_roster_and_ack_after_restart ("unconfirmed Hub fence") did not fail there in 51 runs, so
  its cause is not proven. This branch does not change the Hub code.
- With failed_precondition taken out of the refusals, the Android and the iOS fallback tests both fail.
- NOT RUN: web browser tests (no Chromium on the lane machine), the other goat2-host integration tests, iOS on Xcode 27.2
  (CI), any phone or emulator, and a real pair of machines. The code a phone gets for an older machine's refusal was read
  in the native client source, and the app tests feed it through a fake bridge.

## Open Gaps

- Machine links still carry one `card_changed` per card.
- Marks answered less than 500 ms before a crash are lost (see Plan audit).
- The reply cache keeps the full arguments of a batch, as for every other command.
- The phones wait 15 s for a remote batch while the host waits 30 s for the machine. A slow answer brings the rows back
  although they were marked. Web waits 40 s.
- iOS sends one batch per coordinator for folded children that no counted group covers.
- Mark all in the Android inbox still sends one mark_read per thread and reports success when some fail, as before.
- No phone test covers two machines in one tap, or a partly failed batch with a folded child or an open sheet.

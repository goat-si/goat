# mark_read_many: batched read marks

## Goal

Mark all read on N threads costs one command per machine instead of N. The owning host takes the attention lock once,
writes `ui-state.json` once and publishes one card update. A thread that is gone fails alone. Older hosts and older
machines keep working through single `mark_read`.

Class: contracts, mesh/Pen, host core (full review). Base: goat2 at 0c1534da02.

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
   (`MARK_READ_MANY_MAX`). Zero or more than 500 is `invalid_request` and marks nothing. A repeated thread keeps its
   highest seq.
2. **Result.** `CommandValue.markReadMany { failed: [{ threadId, code, reason }] }`. The command is ok when it ran. A
   thread absent from `failed` was accepted.
3. **Capabilities.** `host_status.markReadMany` for this host, including forwarding a frame that names a machine.
   `ui_thread_control.mark_read_many/1` between machines.
4. **Older machine.** The person's host answers `remote_outdated` before it sends anything. The client then sends single
   `mark_read` to that machine and does not try the batch there again in this session. The fallback lives in the client
   because it already bounds how many single marks are on the way and retries them.
5. **Command lock.** `mark_read_many` runs off the command lock (runs_off_the_command_lock): marks only move forward and
   the attention lock orders them. A cold unread scan of many threads then never blocks other commands. Receipts and
   in-flight dedupe still apply.
6. **Publishing.** New `CardUpdate::RefreshedMany`. The unread cache is warmed first, without a publish lock. Then each
   thread's publish lock is taken with try_lock only, all cards are read and one update is sent while the locks are
   held, so a refresh never follows a deletion. A thread whose lock is busy is published alone after the others are
   released. Nothing waits for a lock while holding one.
7. **Consumers.** `CardUpdate::refreshed()` gives the cards of either variant. Every consumer that reads `Refreshed`
   handles the batch: cards feed, inbox feed, fleet counters and live heads, bot watchdog, proactive deadlines, thread
   event trigger, scheduler run watch, ask expiry. pr_sync keeps ignoring refreshes.
8. **Wire frames.** On a coalescing connection the batch goes out as `cards_changed`, so 500 cards are two frames (the
   256-card contract limit stays). Other connections, including machine links, keep getting `card_changed` per card.
9. **Clients.** A shared helper in packages/goat2-client groups marks by machine, splits at 500, reads the per-thread
   result and falls back to single marks. remoteReadSync uses it. ThreadMode.tsx changes as little as possible because
   another lane edits its setUi loop. Android and iOS batch per host connection and machine with the same fallback.
10. **No mark_launcher_read.** Clients already expand folded children into entries, so a second scope would add a
    contract without a caller.
11. **host-core lines.** Single `mark_read` becomes a batch of one, and the state logic goes to goat2-host-ports, so the
    production line count does not grow.

## Red-first tests

- Contracts: fixture round trip, 0 and 501 entries refused, unknown fields refused.
- Host: 500 threads plus one missing give one `RefreshedMany`, one `ui-state.json` write and one entry in `failed`.
- Host: a batch racing a deletion sends nothing after the removal. A held publish lock neither blocks nor loses its card.
- Cards feed: a coalescing connection gets 256 + 244 cards in two `cards_changed`. A plain one gets `card_changed` each.
- Pen 2: one RPC for a machine with the capability. None sent to a machine without it, which answers `remote_outdated`.
- Clients: one command per machine, split at 500, partial failure, own host without the flag, older machine fallback.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| goat/10ac668a | Perf lane 3 | all of the above | plan only (2026-12-24) |

## Verification Proofs

- Observed: scripts/disk-preflight.sh exits 1 on the lane machine because kache and the OpenSSL headers are missing (free
  space is fine). `pnpm install` and under a minute of `cargo check` ran past that refusal by mistake. The check was
  stopped and its target folder deleted. Rust builds move to a build machine that passes the preflight.
- NOT RUN: every test above.

## Open Gaps

- Machine links still carry one `card_changed` per card.

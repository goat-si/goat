# Hub copies never hold the bot write lock, and go to a quorum of standbys

## Goal

A message to the main bot is admitted at once while the Hub is being copied, whatever the receivers do. A Hub copy goes
to as many standbys as the Raft quorum needs, instead of to every online computer.

## Baseline & Audit Evidence

Baseline `ecf48e4289` (origin/goat2, 2026-12-22). C4: Hub transfer (host-bot), one reader in host-core.

Reported by the owner's Hub: a 77.6 MB archive (1,185 blocks of 64 KiB) copied to 6 computers; main bot messages stayed on
"Sending" and were refused after 30 s; `Hub timer claim failed: Hub copy in progress` repeated every minute.

Read in the code at the baseline (`crates/goat2-host-bot/src/bot/auto_hub/`):

- `transfer.rs:435` (`claim_timers`) and `transfer.rs:480` (`flush_pending(false)`) keep the exclusive `Gates.writes` guard
  through `seal_pending`, that is through the whole network copy. `begin_settled` waits for that guard, and
  `bot_write.rs` gives up after `ADMISSION_TIMEOUT` (30 s). Only the background copy dropped the guard after `snapshot`.
- `transfer/replication.rs:516` copies to the receivers one after another. One RPC is bounded (30 s, `fleet_hub.rs`), one
  copy is not, so a receiver that answers slowly holds `Gates.copying` without a limit.
- `reachable`, `local_reservation` and `tick` choose every online member, and `tick` starts a new copy whenever any online
  member has no receipt. The control record needs only a non-empty receiver set (`state/hub/transition.rs`).
- `ws_host_reads.rs` offers only receipt holders as targets of a planned Hub move, so fewer copies would also remove
  computers from that list although a planned move always seals a fresh copy to its target.

## Decisions

1. **Receiver count** (owner, 2026-12-22): `max(1, voters / 2)`. With the owner that is a voter majority, so any majority
   that survives the owner contains a holder. Order: online voter, online learner, offline voter, offline learner; then a
   current holder (receipt or pending receiver); then the name. All selection goes through one function (`standbys`).
2. **`tick`** copies again only when a chosen online standby has no receipt. It settles once first, because a learner
   looks offline for a moment after each write (#6215).
3. **Fencing a sealed revision.** `mark_dirty` accepts a new revision under the same fence only with a different receiver
   set, and the replicated state machine must not change (mixed versions). With one receiver a write after a sealed copy
   therefore names one extra standby; the next copy re-selects the quorum set. A sole voter with one learner still uses
   the empty set.
4. **A failing standby is replaced.** `complete` keeps the receivers that gave a receipt and fills up from the reachable
   ones that did not just fail. With no alternative the revision stays pending, as before.
5. **Write guard.** `snapshot` runs under the exclusive guard and saves the immutable copy; the guard is dropped before
   the first RPC to a receiver in every path. A later writer sees the saved copy and commits a new revision, which
   `current` and the Clean CAS reject for the copy in flight. The one retry takes the guard again.
6. **Timer claims stay at most once.** The claim runs and is captured under one uninterrupted guard. `Gates.copying` is held until the
   claim is sealed or released, so no other copy can be taken between them. A failed claim is released under a shared
   write guard and then gets its own revision. A planned move must not start in between (it would reuse the saved copy
   and skip the occurrence), so `prepare` and the owner's `Probe` answer refuse while a claim is open.
7. **Bounds.** Copies run concurrently. One RPC of a copy may take 15 s, one copy 10 minutes. An interrupted copy of the
   same revision resumes at the receiver's next block; a newer revision reuses its blocks.
8. **Planned moves** are offered for every eligible online member while the Hub has a clean copy. A takeover still needs a
   voter with the current receipt.

## Accepted trade-offs

- A bot write during a timer claim's copy fences that claim: the occurrence is released and retried by the scheduler. A
  Hub that is written to constantly can delay its timers. Messages win, as the owner decided.
- A planned move to a computer without a recent copy sends the whole archive after the move is prepared; bots do not
  accept writes during that time.
- Three voters of which only two are Hub members: no second receiver set exists, so a write during a copy is refused
  at once (as the background copy already did).

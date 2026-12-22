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
2. **`tick`** copies again only when fewer online machines hold a receipt than the quorum count. It settles once first, because a learner
   looks offline for a moment after each write (#6215).
3. **Fencing a sealed revision.** `mark_dirty` accepts a new revision under the same fence only with a different receiver
   set, and the replicated state machine must not change (mixed versions). With one receiver a write after a sealed copy
   therefore names one extra standby; the next copy re-selects the quorum set. A sole voter with one learner still uses
   the empty set.
4. **A failing standby is replaced.** `complete` keeps the receivers that gave a receipt and fills up from the reachable
   ones that did not just fail. With no alternative the revision stays pending, as before.
5. **Write guard.** `snapshot` runs under the exclusive guard and saves the immutable copy; the guard is dropped before
   the first RPC to a receiver in every path. A later writer sees the saved copy and commits a new revision, which
   `current` and the Clean CAS reject for the copy in flight. Each retry takes the guard again.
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

## Merge with the opt-in setting (#7033 to #7037)

While this was in progress, goat2 made standby copies opt-in and off by default. The owner confirmed that both are wanted.
Merged at `d5373ad510`:

- Off: unchanged from #7033. No copy starts, except for a move or an adoption.
- On, with an empty `hubStandbyMachines`: the quorum count above. A joining machine's adoption goes first.
- On, with a list: a write is copied to every listed machine that answers.
- An idle Hub starts another copy only when fewer online machines hold it than the quorum needs. A machine that keeps
  failing, or a voter that returns while a learner holds the copy, waits for the next write.
- Only the owner knows the list. An owner that does not lead names the listed machines itself after the leader reserved,
  and another leader starts a copy only when no holder is left online.
- A move that keeps failing is still called off after 60 s. The retry delay now survives between passes, so that check
  also runs while a retry waits.
- The move target list is `hub_ops::switch_targets` from #7033. This branch's own version was dropped.

## Review Findings

Plan audit and diff review: one independent reviewer (`claude-sonnet-5-6`, high), four short rounds (plan, diff, merge, fix confirmation).

- Plan: GO-WITH-FIXES, 0 P0, 1 P1. A leader that is not the owner did not check board support before `Prepare`, so a move
  to a member without a receipt could commit and never finish. Fixed in `reserve(target)`.
- Diff: PASS, 0 P0, 0 P1. Its finding that a planned move could wait out an older retry delay was a regression of this
  change and is fixed (the transfer is part of the retry key).

- Merge: GO-WITH-FIXES, 0 P0, 2 P1, both with a list. Each was reproduced by a failing test, then fixed. (1) With one listed
  learner, a write next to a sealed copy was refused, because the spare receiver was the learner itself. (2) An owner that
  does not lead used its one retry to name the listed machines, so a listed machine that refuses copies kept every
  revision uncertified. `replicate` now has two retries.
- Fix confirmation at `7a744b2de1`: PASS, 0 P0, 0 P1. Moving three selection helpers from `replication.rs` to `standby.rs`
  afterwards (file-length ratchet) changed no logic and was not reviewed again.

Found while testing: `gates` keeps only a weak reference, so the retry delays from
2026-12-21-host-cpu-autohub-livelock were dropped whenever no pass or write was running. The background delay never held
between passes. `tick` now keeps the state alive with the host. The retry key uses the pending operation instead of the
revision, because replacing a failed standby advances the revision and would otherwise restart the export at once.

## Tests changed

- `auto_hub_follower_owner_can_write_without_the_leaders_application_rpc` assumed every voter is a receiver. It now names
  the offline voter as the standby itself, and still loses the reply that carries the replacement.
- `issue_6135_multivoter_timer_claim_must_have_a_free_seal` asserted that writers are locked out during a claim's copy.
  It now asserts the opposite.

## Verification Proofs

Red on `ecf48e4289` (tests only, production code unchanged), 4 of 4 failed:

- `auto_hub_flush_admits_bot_writes_while_a_receiver_is_slow` and
  `auto_hub_timer_claim_admits_bot_writes_and_is_released_once`: "a bot write waited for a slow receiver".
- `issue_6135_multivoter_timer_claim_must_have_a_free_seal`: the exclusive guard was held during the copy.
- `auto_hub_copies_only_to_the_voter_quorum` (3 voters, 3 learners): four receivers instead of one.

`auto_hub_stalled_receiver_delays_no_other_copy_and_gives_up` needs the new test bound and has no red run on the baseline.
Its backoff part failed until the weak reference was fixed.

Green on the final code:

- `cargo test --locked -p goat2-host-bot --lib`: 449 passed, 0 failed (contains every `auto_hub` test).
- `cargo test --locked -p goat2-host --test fleet_auto_hub --test board_mesh_hub`: 7 and 15 passed, 0 failed. They form a
  Hub and move it between two hosts over real Pen links.
- `cargo clippy --all-targets --locked -- -D warnings` for `goat2-host-bot`, `goat2-host-core` and `goat2-host-mesh`.
- `cargo fmt --all --check`, `pnpm check:ratchets`, `python3 scripts/check-layers.py --manifests`,
  `node scripts/check-discipline.ts`.

NOT RUN: `lane=full` CI, the opt-in CI jobs, macOS and Windows, a real Hub with a 78 MB archive over a relay.
NOT RUN: `scripts/disk-preflight.sh` refused the machine (no kache); disk was fine and the builds ran without it.
NOT RUN: the `cxc` phase commands (not installed on this host); the phases are recorded here instead.

## Open Gaps

1. (P2) A proactive briefing whose copy is superseded by a bot message is dropped: `proactive/checkpoint.rs` keeps its
   claim when `seal` fails. It already did, but a concurrent message used to wait. Next: release the claim on failure.
2. (P2) A roster edit holds the roster lock through its copy, so messages are refused during it, as before.
3. (P2) A revision certified by fewer standbys than the quorum count (a second one failed) stays usable; `tick` then
   tries to add one. A learner is chosen before an offline voter. In both cases a surviving majority may hold no copy.
4. (P2) No test covers the board refusal under a remote leader, the owner's `Probe` refusal during a claim, a target
   without a receipt in the move list, or the timer race with a follower owner.
5. (P2) With a leader that is not the owner, a move to a machine without board support is refused even if the Hub has no
   boards, because that leader cannot tell.
6. (P2) With five voters, a Hub can copy again on every pass while two standbys are online and one of them refuses.
7. (P3) The write guard is still held while peers are probed before a copy (about one election timeout per probe round).
8. (P3) A holder that is offline longer than the settle time moves the copy to another computer.

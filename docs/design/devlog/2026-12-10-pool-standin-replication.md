# Pool stand-in replication: the main bot's conversation and memory on every desktop

## Goal

With `GOAT2_POOL=1`, when the Pool main bot's machine sleeps, the desktop that takes the Pool's
brain over answers the person live as the main bot, with the main bot's recent conversation,
notes and profile, and nothing an older or fenced primary sends can overwrite what a newer primary
replicated. `GOAT2_POOL` stays off by default (the final flip waits for this lane, Lane B3's UI
callers and a live two-desktop run).

## Baseline & Audit Evidence

Baseline `origin/goat2` `3bcc0f7e955` (2026-12-10, includes #5035 `host_status.poolMain`), rebased
onto `08b12cd5830` before review.

- Inferred from code: the brain lease, its fence and permits exist
  (`crates/goat2-host-core/src/bot/pool_brain.rs`), and the keeper grants a desktop the brain when
  the main's machine lapses, but nothing copied the main bot to that desktop. A desktop that lost
  the main claim has no main bot (`bot/pool.rs` `blocks_local_main`, case A/B archive), so a
  stand-in that held the brain had nothing to answer with.
- Inferred from code: a fresh bot engine session gets its context only from the session brief
  (`bot/brief.rs` `build_with_handoff_options_and_range`: identity, standing rules, notes, the
  20-message / 16 KiB recent conversation from `tail`) and the frozen L1 `<goat_memory>` block in
  its start instructions, which carries `memory/bots/<botId>/MEMORY.md` (the bot's notes file).
  So replicating the profile, the notes file and the conversation the brief reads is enough for a
  stand-in session to continue.
- Inferred from code: `/mesh/rpc` bodies are exhaustively classified (`is_agent_write`,
  `required_peer_rpc_capability`, `is_mutating_peer_rpc`) and older peers decode with
  `deny_unknown_fields`, so a new body must be capability gated.

## Decisions

- Transport: push from the brain holder over Pen 2 (`PeerRpcBody::PoolReplicaPush`, capability
  `pool.replica/1`, `ControlThreads`: owner-trusted full peers, never a worker). It is host-origin,
  so it is not an agent write; the receiver checks the replica's own fence. Raft entries were not
  used: the record stays small and its entry format unchanged.
- Wire: `crates/goat2-contracts/src/pool_replica.rs` `PoolReplica` (peer-only, no TS binding, so
  `packages/contracts-rs` is unchanged): profile (name, purpose, instructions, face), the newest
  200 messages within 512 KiB (16 KiB each; the person's human inputs and the bot's `user.notified`
  lines, as the brief's tail reads them; the watchdog's notices left out), the notes file up to
  256 KiB (the notes write limit; larger or unreadable is sent as `memoryOmitted`, which a
  receiver treats as unknown and keeps the notes it has). Live secret values are redacted from
  the profile, the conversation and the notes before anything leaves the machine.
- Fence (`bot/pool_sync.rs` `admit` + `receive_with`): a replica is kept only when it names the
  Pen-proved sender and the journal's main bot, is newer than `floor` (the newest fence this
  machine took or held; a promoted stand-in raises it to its own lease), is above the lease this
  machine holds now, is newer than the held `(fence, seq)`, and a quorum of the receiver's own
  record confirms the fence is the sender's live lease with the margin (`verify_fence_with`). The
  local check runs again after the quorum answer under the same lock; the file is replaced by one
  synced rename. Any refusal writes nothing.
- Stand-in: a fixed bot id `pool-standin`. `main_bot_of` fences it by id whatever its role, so it is
  gated during every transition. It is created or restored as role main only while this desktop
  holds the brain, the journal names the main elsewhere and a replica of that main is held;
  without a replica no stand-in answers (fail closed). Seeding (profile, notes file, a forgotten
  brief record so the next message starts a fresh briefed session) happens once per replica. When
  the brain moves away it becomes an archived member (its runs stop, queued input is cancelled
  like any archive), so this desktop's Bot home shows the main's machine again.
- The stand-in's brief carries the replicated conversation followed by its own
  (`pool_sync::replicated_tail`, budgeted like `brief::tail`).
- The keeper runs one replication step after each tick in its own task (`pool_sync::kick`), so a
  slow desktop never delays the lease renewal. A snapshot is rebuilt only when its source changed
  (thread length, notes revision, profile, base replica, fence); each desktop gets it once.
- Failback: the stand-in publishes too, so the main's machine keeps the stand-in's replica once it
  is awake. When it takes the brain back it takes that replica in once (`pool_sync::absorb`, run
  by the keeper right after its tick and before anything is sent; marked `absorbed` in the
  replica file). The main bot's notes become the stand-in's whole only when they are still the
  ones the stand-in was seeded from (each replica carries `memoryRev`, the stand-in sends back the
  one it started from as `memoryBase`), else the stand-in's new lines are added; the stand-in's
  conversation continues in the main bot's brief and its next replicas; its next message starts
  a fresh briefed session. Until the replica is taken in, the brain gate refuses every write of
  the main bot (`pool_sync::failback_pending`).
- Only a bot's primary chat continues a replicated conversation; its chat tabs keep their own.
- With the Pool off the brain gate refuses every write of the stand-in, and host start retires a
  stand-in an earlier run left answering (`pool_sync::retire_when_off`).
- A replica is kept only while the quorum's permit is still good at the write.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_pool-standin-replication` | Lane B2 | contracts + peer wire + host replication | see PR (2026-12-10) |

## Verification Proofs

- RED (observed): `cargo test -p goat2-host-core --lib bot::pool_sync` against a naive baseline of
  `pool_sync.rs` (every push kept with no fence, floor or switch check, no stand-in, no replicated
  tail): 4 failed (admission, Pool off, stand-in reply, fenced primary), 1 passed. With publishing
  removed: `the_brain_holder_replicates_the_main_bots_conversation_and_memory` failed.
- GREEN (observed): `cargo test -p goat2-host-core --lib -- bot::pool mcp::remote_dispatch::security_tests bot::brief`:
  86 passed. Final-head gates are listed in the PR.
- Review round 1 (Codex gpt-6.1-terra xhigh): BLOCK, four P1s (failback lost the stand-in's turns
  and notes; profile fields not redacted; an omitted notes file emptied the receiver's; a stand-in
  left active answered ungated with the Pool off) and one P2 (the quorum permit was not checked at
  the write). All fixed. RED (observed, each fix turned off): `cargo test -p goat2-host-core --lib bot::pool_sync`:
  4 failed (`the_main_takes_back_what_its_stand_in_said_and_noted`,
  `a_replica_carries_no_live_secret_value`, `a_replica_without_notes_keeps_the_stand_ins_notes`,
  `a_stand_in_left_active_never_answers_with_the_pool_off`), 6 passed. GREEN with the fixes:
  `cargo test -p goat2-host-core --lib -- bot::pool bot::brief`: 84 passed.
- Review round 2 (same reviewer, final round): BLOCK, three P1s (the notes baseline was recorded
  at send time even when delivery failed, so a failback could replace newer main notes; the main
  bot could answer between taking the brain back and taking the stand-in's replica in; stand-in
  chat tabs got the replicated primary conversation). All fixed in the next commit. RED
  (observed, each fix turned off): `cargo test -p goat2-host-core --lib bot::pool_sync`: 3 failed
  (`failback_keeps_main_notes_the_stand_in_never_got_and_waits_for_them`,
  `the_main_takes_a_stand_ins_notes_whole_only_when_its_own_did_not_change`,
  `a_promoted_stand_in_replies_with_the_replicated_conversation_and_memory`), 8 passed. GREEN:
  `cargo test -p goat2-host-core --lib -- bot::pool bot::brief`: 85 passed. Per the two-round limit
  (AGENTS.md "Review rules") there was no third round; the fixes are covered by those tests.
- NOT RUN: a live two-desktop session with `GOAT2_POOL=1` (owner decision; the switch stays off).

## Open Gaps

1. A stand-in's turns reach the main bot only through its brief and replicas, not its own thread
   log; and only if the main's machine was awake to take the stand-in's replica before it took
   the brain back (a primary that wakes and takes the brain back while the stand-in is already
   unreachable answers without them). Notes withdrawn on only one side stay after a merge where
   both sides changed. An absorption that keeps failing (an unreadable notes file) holds the main
   bot's writes back until it succeeds (logged).
2. Shared (person-level) memory and chat tabs are not replicated; only the main bot's session
   thread, notes file and profile.
3. A live engine session of the main bot on its own machine is not rotated by a replica.
4. Archiving the stand-in when the brain moves cancels input queued to it there (the person
   resends on the main's machine).
5. Clients other than this desktop's own Bot home are not told a stand-in answers
   (`host_status.poolMain` still names the main's machine); Lane B3 owns the UI callers.

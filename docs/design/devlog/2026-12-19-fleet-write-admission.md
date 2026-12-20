# Fleet writes during Hub handover

## Plan and scope

CI 50511202198 job 155855698520 reported a refused first real send to the
new Hub on `262794c8b5`. The C4 check is whether a Ready owner can admit
both bots while a background reader is active and still refuse a stale roster.
Keep all deadlines, lease checks, receipt checks and Raft preconditions.
Limit any change to the conflicting operation and its regression test.
Reverting the patch must need no protocol or persisted state change.

## Investigation

At the base, `crates/goat2-host/tests/fleet_auto_hub/ready.rs:86-136`
waits for a local lease, verifies a pinned snapshot and stale refusal, then sends.
`crates/goat2-host-core/src/core/actor/bot_write.rs:93-167` replaces the
internal UI admission error with a single message. Trace the internal error
and order proposals locally before assigning a cause.

- H1. An expired permit or revoked owner should fail a fence check.
  A live fence with a rejected revision comparison would rule this out.
- H2. Slow readers or a stalled seal should exhaust the admission deadline.
  A prompt Raft refusal would rule this out.
- H3. Idle replication and a writer can both reserve one revision at
  `crates/goat2-host-bot/src/bot/auto_hub/transfer.rs:287-321,481-520`.
  Distinct base revisions or absence of a second proposal would rule this out.

Exercise the ordering with an owner and a caught-up learner. Check the first
reservation and the eventual verified copy, then run the unmodified Fleet
integration suite and affected bot tests including denial cases. Require
independent review before handing off a local bundle. Escalate if the failure
cannot be reproduced or a fix would require relaxing authority checks.

## Audit

The plan review flagged remote Reserve requests that validate their scope
before taking admission at `crates/goat2-host-bot/src/bot/auto_hub/transfer/wire.rs:199-230`.
The moved owner in `crates/goat2-host/tests/fleet_auto_hub.rs:305-306,390-404`
is the only voter. Restrict coordination to the owner acting as leader.
Preserve remote scope checks. The amended plan passed review with zero P0/P1.

## Reproduction

On the frozen base, temporary scheduling barriers delayed only the order of
the two reservations. The original Fleet handover test failed in 256.04 s
at `fleet_auto_hub.rs:96`. Both peers were online. The idle tick advanced
generation 2 from revision 2 to 3. The UI writer proposed another operation
against revision 2 on the same live fence 52. Raft returned `revision conflict`
within milliseconds. This rules out H1 and H2 in the reproduction. CI masked
its reason, so this cannot identify its exact interleaving.

The two reservation paths and revision check were present at `f228f8aa9b`
(#6039). With one owner and one caught-up learner, both before and after
`ad1a7a4e21` (#6470), an unsealed first write calls the same reserve function.
There is no evidence that #6470 introduced this race.

With all diagnostics removed, `cargo test --locked -p goat2-host-bot --lib
idle_copy_yields_to_the_owners_first_write` failed with the same revision
conflict. The idle copy had already advanced the record when its drain found
the active writer. Replaying the test binary reproduced that failure.

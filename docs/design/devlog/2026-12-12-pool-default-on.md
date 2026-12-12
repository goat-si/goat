# Pool on by default (`GOAT2_POOL`)

## Goal

The Pool (one main bot across a person's desktops, its replica on every desktop and the brain
failover between them) is on without setting `GOAT2_POOL=1`. Only `GOAT2_POOL=0` / `false` /
`off` turns it off. Upgrading a machine or a fleet loses no conversation, and a desktop without a
control record works as before.

## Baseline & Audit Evidence

Baseline `origin/goat2` `16b6fb7d646` (2026-12-12). Owner decision in the lane brief: flip the
switch to default on, keep the explicit kill switch.

Inferred from code (paths at the baseline):

- One parser, one switch per process. Only `goat2_control::node::pool_switch_from_env`
  (`crates/goat2-control/src/node.rs`) reads `GOAT2_POOL`. `ControlNode::start` takes it for the
  founder mark in `add_learner` (`crates/goat2-control/src/node/membership.rs`); goat2-host-bot
  `pool::start` takes it at host start into `BotState::pool_on`, which the join, the brain keeper
  and gate, the replica sync, the view, the stand-in and the proactive checkpoint read. No app or
  other crate parses it (the web, mobile, contracts and host-core mentions are comments).
- The Pool acts only on a machine whose control record runs. `ControlPlaneConfig::from_env`
  (`crates/goat2-host-mesh/src/control_plane/handle/config.rs`) stays `Disabled` unless
  `GOAT2_CONTROL_PLANE` is set or `<dataDir>/control/cluster.json` exists, and the desktop app sets
  neither. With no record the join loop and the keeper idle and `pool_brain::in_pool` is false.
- Two regressions the flip would have shipped (fixed here):
  1. `proactive/checkpoint.rs` `claim_before_emit` replicated the claim ledger whenever the switch
     was on. Outside a Pool that fails `pool_not_joined` after the claim is committed, so the
     briefing is skipped and every retry is `AlreadyClaimed`: proactive output stops on every
     standalone desktop.
  2. `pool_brain::output_still_valid`, `output_permit` and `dispatch_fence` refuse a main-bot
     thread with no recorded gate decision ("no brain check preceded this write"). With the switch
     on that refused standalone machines on paths that check before any gated tool ran on the
     thread since start: the proactive project-memory sync (`proactive/engine.rs`
     `verify_fence_now`) and a wait wake (`wake_fence_valid` in the actor's accept path).
- Review R1 (2026-12-12) found a deletion path the flip makes reachable on every multi-machine
  record: case A's `is_empty_main` read only the main bot's session thread, while
  `delete_bot` also deletes every chat tab. A losing desktop whose main bot talked only in a
  chat tab lost that conversation. Fixed: every chat of the bot (session thread and chat tabs,
  open or closed) and a scheduled task on any of them make it not empty, so it is archived.
- Review R2 (2026-12-12) found that every keeper tick spawned and tracked a replica-sync task
  (`pool_sync::kick` + `Host::track`, whose handles are kept until shutdown): about 17,000
  kept handles a day on every machine with a control record once the switch is on. Fixed: one
  tracked worker per host that `kick` wakes.
- Review R2 also measured that with `GOAT2_POOL_ROLE=worker` in the env (a headless lane host)
  88 of the goat2-host-bot unit tests failed once the switch is on by default, because host start
  now remembers the role. Fixed: `BotState::pool_role` pins the role before start, and this
  crate's unit-test runtime pins none.
- Upgrade audit of `bot/pool.rs` (join), `pool_brain.rs`, `pool_sync.rs`, `pool_view.rs`:
  - A losing desktop's main bot with any conversation, notes, instructions or scheduled task is
    demoted and archived as `<name> archive (<machine>)` with its thread whole and one notice
    (case B); only an empty one is removed (case A). Every step is journaled first
    (`pool/join.json`), so a cut-off run ends the same way.
  - A record formed by several machines has no founder (`mark_founder_if_alone` marks one only
    while a record has a single voter and no learner), so on an existing multi-machine record the
    first committed main claim wins.
  - `GOAT2_POOL_ROLE` unset means desktop. A headless host with a main bot (every host makes one at
    its first start) claims like a desktop and can win that race; the desktops' main bots are then
    archived (kept) and the Pool's main bot is the headless host's. `HostOwner::Service` cannot
    tell headless hosts apart (a desktop's own host is `Service` once it detaches or runs as a
    service), so no role is inferred.
  - Mixed builds: Pool entries need every voter to have recorded entry format 3
    (`ControlNode::format_ready`), and only a Pool-on join records it. While a voter still runs an
    older build with the switch off, an upgraded desktop in a record of two or more machines counts
    as in a Pool (`in_pool`) but cannot take the brain, so its main bot's non-read tools are
    refused `brain_fenced` until every voter runs this build.

## Decisions

- Parser: `pool_switch_from(raw)` is on unless the trimmed, lowercased value is `0`, `false` or
  `off`; unset, empty, non-UTF-8 and unknown values are on (owner brief).
- `BotState::pool_switch` (a `OnceLock<bool>`) lets a test pin the switch before host start, so
  tests never depend on the env they run in. Production never sets it; the host and its control
  node keep reading the same env.
- The checkpoint replicates only when `pool_brain::in_pool_now` says this machine is in a Pool, the
  same rule the gate uses.
- With no recorded gate decision, the three later gate checks treat a machine with no control
  record and a journal that never enrolled or named a main as not gated, which is what
  `output_allowed` decides for it. Anywhere else they still refuse.
- A recorded "not gated" decision holds only while the join journal still says the machine never
  enrolled, and the checkpoint decides whether to replicate right after its gate and before it
  writes the claim (review R1 P2s).
- Replica sync runs in one tracked worker per host; a kick while a step runs is kept (one more
  step follows) instead of being dropped.
- The checkpoint replicates exactly when its own gate recorded a brain permit on the main bot's
  thread (`pool_brain::gated`); for any other thread (none, or the archived former main bot
  of a desktop that lost the claim) it replicates whenever the machine is in a Pool
  (`in_pool_now`), so a losing desktop never emits unreplicated (review R2 round 2).
- With no control record the Pool keeps no timer: the join task (`pool::join_loop`) and the
  brain keeper (`pool_brain::keep_loop`) end once the installed control plane is `Disabled`
  (the slot is set once at server start and a disabled handle never becomes active), after the
  keeper clears the held brain and kicks the replica sync once. Without this every desktop would
  wake twice every 5 s for good once the switch is on.
- The headless claim race and the mixed-build window are reported, not redesigned here: both sit in
  the claim and fence rules (C4). Workarounds below.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_pool-default-on` | Pool default-on lane | switch flip, two regression fixes, tests, this entry | see the PR head |

## Verification Proofs

Observed on this lane's commits (base `16b6fb7d646`), on an idle lane Mac:

- RED before the fix, GREEN after, each with only that one production change undone:
  - old parser: `cargo test -p goat2-control --lib -- switch_tests` FAILED
    (`the_pool_is_on_unless_goat2_pool_turns_it_off`), and the three host-bot tests that start a
    host with `GOAT2_POOL` unset failed: `two_desktops_join_the_pool_by_default_and_lose_no_conversation`
    and `a_desktop_without_a_control_record_works_as_before_with_the_pool_on` ("an unset
    GOAT2_POOL leaves the Pool on"), and `the_host_claims_its_main_bot_once_its_control_plane_is_installed`.
  - no gate fallback: `a_desktop_without_a_control_record_works_as_before_with_the_pool_on` FAILED
    with `Err(Unconfirmed("no brain check preceded this write"))`.
  - no early end on `Disabled`: `the_pool_tasks_end_on_a_machine_without_a_control_record` FAILED
    (`the join ends without a control record: Elapsed(())` after 10 s).
  - case A reading the session thread only:
    `case_b_a_main_bot_that_talked_only_in_a_chat_tab_is_archived_with_the_tab` FAILED with
    `Discarded { bot_id: BotId("goat") }` (the bot and its tab deleted) instead of `Archived`.
  - a recorded not-gated decision kept after enrollment:
    `a_not_gated_decision_from_before_the_join_enrolled_does_not_outlive_it` FAILED.
  - a task per kick: `keeper_ticks_reuse_one_replication_task` FAILED ("twenty kicks track one
    replication task").
  - no role pin, with `GOAT2_POOL_ROLE=worker`: `cargo test -p goat2-host-bot --lib` 115
    passed, 88 failed; with the pin 203 passed, 0 failed.
  - checkpoint replicating only on a recorded permit for any thread: the losing desktop's step in
    `two_desktops_join_the_pool_by_default_and_lose_no_conversation` FAILED (`Claimed` instead of
    `PoolNotPrimary`).
  - old checkpoint condition: the same test FAILED with
    `PoolNotPrimary("pool_not_joined: missing local machine or main bot")` instead of `Claimed`.
- `cargo test -p goat2-control -p goat2-host-bot`: goat2-control 107 lib + 23 failover + 3 hardening
  + 3 pool + 5 pool_brain passed; goat2-host-bot 199 passed, 0 failed (including
  `two_desktops_join_the_pool_by_default_and_lose_no_conversation`).
- `cargo test -p goat2-host-mcp-dispatch --lib -- pool_brain brain_tests`: 32 passed.
- `cargo clippy -p goat2-control -p goat2-host-bot --all-targets -- -D warnings`: exit 0.
- `python3 scripts/check-layers.py --manifests`: ok, 61 crates, 0 violations.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Red on the base, not from this change (no file of the failing area is in this diff):
  `cargo test -p goat2-host-core --lib` 807 passed, 1 failed:
  `command_value_stays_small_enough_for_the_debug_command_stack` (`CommandValue` 8296 > 8192 bytes,
  a goat2-contracts type); goat2-host-mcp-dispatch `setting_descriptors_match_all_host_settings_fields_with_zero_drift`
  and `settings_schema_matches_host_settings_and_control_allowlist` (`memoryDreamModel` missing from
  the settings schema); `pnpm check:ratchets` `loop-string-concat` 221/217 and
  `web-components-dir-files` 715/713 (TypeScript only).
- NOT RUN: a live two-desktop upgrade on real machines; `cargo test -p goat2-host` integration
  suites (see the PR for the final head's runs).

## Open Gaps

1. Mixed builds and the kill switch on fleets with a control record: Pool entries need every
   voter to have recorded entry format 3, and only a Pool-on join records it. So until every
   voter runs this build, and for as long as any voter runs with `GOAT2_POOL=0`, the other
   machines' main bots refuse non-read tools. Turn the switch off on every machine of a record or
   on none, and update a record's voters together. Next step: let the gate treat a record that
   cannot write Pool entries yet (a voter below format 3, confirmed by a linearizable read) and
   holds no Pool state as outside a Pool.
2. Headless hosts can win the main claim on a record with no founder. Workaround: start each
   headless host once with `GOAT2_POOL_ROLE=worker` before its first start with this build (it is
   remembered in `pool/join.json`; a machine that already holds the main keeps it), then drop the
   variable so it does not reach agent shells: with it set, goat2-host-mcp-dispatch lib tests that
   build bot hosts fail (53 at `bffe294`, review R2). Next step: a host signal for headless that a
   desktop host never has, or a claim rule that prefers a main bot with a conversation.
3. A control plane that is configured but `Failed`, `Stopped` or `Superseded` counts as in a Pool
   (fail closed), so its main bot refuses non-read tools until the record runs again.
4. Default on alone does not give multi-machine bot history: each machine still needs a running
   control record (`GOAT2_CONTROL_PLANE` or an existing `control/cluster.json`).
5. Fix-forward notes from the reviews: `standalone` reads the control-plane state before
   the journal (re-read it after); the host and the control node each snapshot `GOAT2_POOL` at
   their own start; about 15 doc comments outside goat2-host-bot still say `GOAT2_POOL=1`; a
   replica push that reaches a desktop before host start sets `pool_on` is refused `pool_off`;
   `GOAT2_POOL`, `GOAT2_POOL_ROLE` and `GOAT2_CONTROL_PLANE*` are not in the agent env scrub list.
   A panic inside one replication step ends the worker with its flags still set, so replication
   stops until restart (the per-tick task it replaced left `pool_sync_running` set the same way); reset
   both in a drop guard.
6. NOT RUN: a live two-desktop upgrade on real machines.

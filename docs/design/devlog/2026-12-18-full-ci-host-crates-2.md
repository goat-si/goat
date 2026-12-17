# Full-suite host-crates reds after #6270 (run 50141978381)

## Goal
The two `Rust tests (host-crates)` failures of `lane=full` CI run 50141978381 on `goat2` `7ace42f00f88` stop
depending on machine load: `goat2-host-bot` `issue_6215::local_only_routines_never_block_the_bots_other_timers_or_copies`
and `goat2-host-memory` `recall::tests::v3::v3_recall_pulls_named_entity_and_open_task_with_tags_within_budget`.

## Baseline & Audit Evidence
Baseline `origin/goat2` `62b313f8f6` (contains #6270). Both tests pass on an idle Mac and fail under load (observed).

- **Memory recall (observed, then read in code).** `hybrid_multi_term_v2` (`crates/goat2-host-memory/src/memory/recall/backend.rs`)
  gave each probe a fixed wall-clock budget from a hardcoded 60 ms (joined probe 40 ms, single-term probes 5-6 ms),
  whatever deadline the caller passed (120 ms live, 10 s in the tests). A probe past its budget skips the FTS lane
  (`crates/goat2-memory/src/search/hybrid_v2.rs`), its hits fall from the Hybrid score scale (about 39k) to Exact only
  (about 23k), and the best-per-path merge puts the filler page above the open task. Forcing the `report` and
  `Dana Kim` probes to a zero budget reproduced the CI output exactly (`["entities/dana-kim.md", "concepts/general.md"]`).
- **#6215 timer claim (observed with temporary instrumentation).** Under load the claim failed with
  `Hub membership changed` and no probe at all: `View.online` counts a member only when its matched index reaches the
  leader's last log index (`crates/goat2-control/src/node/status.rs` `build_status`), so right after the owner's own
  write the healthy learner looked offline and `claim_timers` took the solo/unprotected branch, which its re-check
  refuses. #6270's receiver-side catch-up covers only the apply lag after a probe arrives.

## Decisions
- Recall search slices follow the caller's deadline: `primary_search_time_budget(deadline) = deadline / 2` for shared
  and bot recall (production unchanged: 40/6/6/6 ms).
- `ControlNode::settle_followers(peers, within)`: a leader waits, bounded, for the given members it heard from
  within the answer window that trail by at most 32 entries. The Hub settles (two heartbeats) once per write, before
  any Hub lock and only when the reservation is not local-owner, and once per timer claim (review r1 P1).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/full-ci-host-crates-2` | GOAT thread (this lane) | both fixes | see the PR |

## Verification Proofs
Observed on this machine (15 cores), base `62b313f8f6` against the branch:
- Memory, three parallel full-crate copies with busy loops on every core: base 2 of 24 runs fail with the CI output,
  branch 0 of 21; the v3 module alone under busy loops 50 of 50 on the branch; full crate 351 passed.
- #6215 `local_only`, three parallel copies with busy loops: base 2 of 60 fail (`Hub membership changed`), branch 0 of
  24 (first fix) and 0 of 24 (after r1); 25 of 25 sequential runs pass.
- `goat2-control` `settle_followers_waits_for_a_learner_that_just_missed_the_leaders_newest_entry` 20 of 20; all
  `goat2-control` tests pass; `goat2-host-bot` `auto_hub` + `pool`: 162 passed.
- clippy (`goat2-control`, `goat2-host-bot`, `goat2-host-memory`, `--all-targets -D warnings`), `cargo fmt --check`,
  `pnpm check:ratchets`, `git diff --check`, `check-discipline`: exit 0.

Observed, not caused here: on this busy Mac a full `goat2-host-bot --lib` run fails 9-10 `clear_session_tests` /
`slack_runtime_tests` 5 s waits on the base and the branch alike, and `recall::prewarm` `prewarm_runs_in_parallel...`
fails its 50 ms wall-clock bound under the artificial load on base and branch alike.

NOT RUN: `lane=full` CI on the branch head.

## Open Gaps
- Probes cut short still mix score scales in the merge under real deadline pressure (production behaviour, unchanged).
- Review r2 P2 (fix forward): `begin` skips the settle whenever the view is `local_owner`, but a roster editor
  (no ordinary producer) still reserves through the `online`-based path; in a one-voter, two-learner fleet both
  learners can trail that roster CAS. Next: skip only when the write is an ordinary producer's local reservation.
- Review r2 P3 (fix forward): the `goat2-control` settle test still uses a 3.16 s freshness window and a 200 ms real
  timeout; next: controlled time and a signal when the wait has started.

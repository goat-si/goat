# Hub bot routines keep firing when a routine is local-only (#6215)

## Goal

In a Hub with two or more desktops, a routine bound to a bot chat with a gate script or a webhook trigger (even a
disabled one) made every other routine bound to a bot chat skip silently: `lastRunStatus` stayed `never`,
`lastRunError` stayed empty and only the host log said `Hub timer claim failed {"phase":"seal","err":"bound routine
requires local settlement"}`. Every routine must keep firing and the Hub copy must keep replicating. A failure that
still happens must be visible on the routine and must not lose the occurrence.

## Baseline & Audit Evidence

Base `e75a058c83` (origin/goat2), rebased onto `169249c4a8` (no crate changes in between). C3: host-core
`BotRuntime` trait, host-bot Hub transfer and archive, host-ports schedule store, host-scheduler runner.

- Every Hub seal (timer claims, roster seals, background copies) re-exports the whole archive
  (`transfer/replication.rs` `snapshot`). `auto_hub/archive/routines.rs` `capture` refused the entire export when
  any bound routine had `gate_script` or a webhook schedule, without looking at `enabled`.
- `auto_hub/transfer.rs` `claim_timers` ran `claim()` (advancing `next_run_at_ms`) before `seal_pending`; on a
  failed seal the advanced occurrence was never fired anywhere. The old test
  `uncertain_bot_timer_seal_never_dispatches_or_schedules_a_retry` pinned that loss.
- `host-scheduler/src/runner/dispatch.rs` only logged the failure.
- A refusal after a committed `Prepare` would wedge the Hub: `HubState::ready()` is false while a transfer is pending,
  and there is no cancel path for a stuck move. So a move cannot be refused for local-only routines once it started.

## Change

- Local-only routines (gate script or webhook) never enter a Hub archive; they stay on the computer that holds the
  script or credential and run there while it is the Hub. Every copy, move and adoption seal carries the others.
- A computer that installs its own verified adoption seal (late-solo adoption, `migration.rs` grant path) stages it
  with `archive::stage_own`, which writes a durable `own` marker bound to that receipt; activation then rebinds its
  local-only routines to the installed chats. Thread ids are scoped to their computer, so no other install rebinds.
- `BotRuntime::claim_bot_timers` takes a `release` callback. When the seal fails after the claim, `claim_timers`
  calls it under the same exclusive admission and then reserves a new Hub revision (as any write after a sealed copy
  does), so a stale copy holding the claim cannot be certified over the release. If that reservation is refused it is
  logged; an ownership change before the next claim can then still skip that occurrence.
- The runner's release calls `ScheduleStore::release_claimed_tasks`: the claimed occurrence is due again (CAS on the
  claimed watermark and `enabled`), and the routine shows `failed` with the reason (a running run stays `running`).
  The next run clears it. Firing stays at most once: only an owner whose later claim seals can dispatch.

## Verification

Red first (each fix reverted locally, tests run, fix restored):

- `cargo test -p goat2-host-bot issue_6215`: with the old `capture`, the copy test failed with
  `compatible learner did not certify the snapshot: Some("bound routine requires local settlement")` and the move
  test timed out in `move_home`.
- `cargo test -p goat2-host-scheduler unsealed_bot_timer`: without the release the occurrence was advanced
  (`next_run_at_ms` one hour later) and lost.
- Without the post-release revision, the certified copy showed the released occurrence one hour later.
- Without the rebind, and with an unconditional rebind, `local_only_routines_stay_home_and_follow_a_self_installed_archive`
  failed (routine left on the old chat; a foreign routine with a colliding chat id redirected).

Fresh on the final head: `cargo test -p goat2-host-bot -p goat2-host-scheduler -p goat2-host-ports -p goat2-host-core`
(330 + 67 + 374 + 640 passed, 0 failed), `cargo clippy --workspace --all-targets --locked -- -D warnings`,
`cargo fmt --all --check`, `pnpm check:ratchets`, `node scripts/check-discipline.ts` (0 findings),
`git diff --check`.

Independent review: Codex `gpt-6.3-astra` (high). Round 1: 0 P0 / 2 P1 (stale sender copy after a release; late-solo
adoption stranding local-only routines), fixed. Round 2: 0 P0 / 1 P1 (rebind by raw chat id on foreign installs),
fixed with the verified self-install marker; fix confirmation 0 P0 / 0 P1.

NOT RUN: `lane=full` CI and the opt-in CI jobs (lane brief: no CI labels); the other-OS post-merge run.

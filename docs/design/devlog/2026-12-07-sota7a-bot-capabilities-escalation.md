# SOTA-7A: 6-bit bot session capabilities and escalation guard

## Goal

Every bot session runs under a 6-bit `BotSessionCapabilities` ceiling (personal memory, history,
context awareness, personal skills, personal vaults, chats) that only narrows along spawn, Slack and
peer paths (intersect, never widen). An agent cannot use a more capable thread as a confused deputy:
a message that escalates capability, tools or runtime mode is refused for non-interactive senders
and needs a person's approval in the local app for a run that person started; no peer, agent or MCP
client can answer that approval.

## Baseline & Audit Evidence

- Implementation branch `goat2_bot_cap6_and_escalation` at `4d7e96b0a5` (19 commits on
  `efccaedd98`), paused on 2026-12-06 with uncommitted partial fixes for two open review findings
  (reported by the paused SOTA-7A thread and its reviewer).
- Review R2 (gpt-6.1-terra xhigh) at `4d7e96b0a5`: FAIL.
  - P1: revoking `personal_vaults` left already-running bots and their children connected to
    user-configured external MCP servers; the gated-start retry reused the same server list.
  - P2: restricted bots (unlinked Slack, bots not owned on this device) got no brief at all, losing
    identity, standing instructions and session/worker rules.
- Finish lane started on `origin/goat2` `834e92c521` (174 commits past the old base).

## Decisions

- Merge, not rebase: `bf82e9da39` merges `4d7e96b0a5` onto `834e92c521`. Upstream had split
  `Actor::handle` into per-area handlers (`msg_part`); the escalation messages
  (`ApprovedInput`, `ResolveEscalation`) and guards were ported into that split, and the
  `approved` escalation argument sits beside upstream's new `child_report` argument on
  `accept_with_ceiling`. The capability `VaultPolicy` threads through upstream's
  `run_with_engine_and_secret_policy` next to the REPL `SecretVaultPolicy`. The peer control
  gate keeps upstream's fail-closed check plus the `human_required` refusal for escalation
  approvals.
- P1 (`400354d87b`): any capability narrowing stops the bot's running and idle sessions and
  those of its children (children first, `StoppedBy::CapabilitiesChanged`, remote descendants
  through the queued remote cancel), as a tools narrowing already does. Each session records the
  (policy generation, capabilities) it started under; the send gate, the non-gated start and
  `on_started` refuse a session whose policy is stale, and the gated-start retry rebuilds skills
  and external MCP servers under the current capabilities.
- P2 (`400354d87b`): `apply_restricted_brief` gives restricted bot threads their identity,
  standing instructions and session rules, and restricted workers their identity and worker rules
  (`brief::restricted_worker_prefix`), never notes, conversation history or handoff context.
- Post-suite fixes (`aca02a3b47`). The first full workspace run found 42 failures from this
  branch; the same binaries pass on `origin/goat2` `f93e4bf68e` (core_behaviour 294,
  memory_tools 3, the Slack framing test):
  - `MemorySendGate` holds a weak host reference. Since the P1 fix every gated session gets a
    gate, sessions keep their start gate, and the strong `Host` clone kept the old store locked
    across a restart (37 `core_behaviour` `Locked` failures).
  - Two upstream `cross_thread` tests expected a hard runtime-mode refusal from a person-started
    sender. Per the SOTA-7A brief (keep the hard denial for non-interactive callers, ask a person
    for interactive ones) they now assert an approval handoff and no delivery, and one adds an
    agent-started sender that is still refused with `runtime_mode_escalation_denied`.
  - Tests that used thread ids with no card now use real threads (capability lookup fails
    closed), the SOTA-6A Slack framing test reads the unlinked conversation key, a capability race
    test expects the stopped sender's `no_active_run` (the admission recheck is covered by its
    neighbor), and the spawn ceiling test raises its bot's lane limit above upstream's default 4.
  - Contracts regenerated: `LatestRunOutcome` has no `capabilities_changed` (the WIP's
    generated file carried it without the Rust variant).
- Modified pre-existing test
  `switch_blocker_tests::personal_memory_revocation_during_a_running_turn_withholds_shared_memory`:
  a revocation now stops the in-flight run, so the test sends a fresh message after the stop. It
  keeps the shared-memory and notes assertions and now checks that no turn carries shared memory;
  it no longer asserts delivery of the interrupted message (intended; R3 agreed).
- `clippy::collapsible_if` fix in `handle_remote_cancel` (no behavior change).

## Branches & Commits

- Branch `goat2_bot_cap6_and_escalation_finish`: `bf82e9da39` (merge), `400354d87b` (R2
  fixes), `aca02a3b47` (post-suite fixes), then the clippy fix and this entry.

## Verification

- Red-first (observed): with only the tests and the new `StoppedBy` variant on `bf82e9da39`,
  `cargo test -p goat2-host-core --lib -- sota7a_r2` failed 3 of 3
  (`sota7a_r2_revocation_stops_bot_and_child_sessions`,
  `sota7a_r2_revocation_during_gated_start_never_delivers_server`,
  `sota7a_r2_unlinked_slack_preserves_instructions_without_personal_context`); with the fix all
  3 pass. The restricted worker rules assertion failed on the WIP fix alone and passes after
  `restricted_worker_prefix`.
- Review R3 (gpt-6.1-terra xhigh, static): PASS at `400354d87b` and PASS at `aca02a3b47`, no
  P0/P1.
- `cargo test --locked --workspace --no-fail-fast` at `aca02a3b47` (observed): 10269 passed,
  1 failed, 29 ignored. The failure is
  `worktree::host_tests::removal_tests::worktree_replaced_or_symlinked_path_is_refused`, a
  pre-existing flake: `origin/goat2` `f93e4bf68e` fails it 3 of 150 isolated runs.
- `cargo fmt --all --check`, `cargo test -p goat2-contracts --test generated` (6 passed),
  `pnpm -r typecheck` and `pnpm check:ratchets`: exit 0 (observed). `cargo clippy --locked --workspace --all-targets -- -D warnings` after the clippy fix: exit 0 (observed).
- NOT RUN: macOS post-merge host run (this lane ran on Linux).

## Open

- P2 (R3, fix forward): `crates/goat2-host-core/src/core/actor.rs` gated-start retry resets all
  `SessionSkills` when `personal_skills` is off, dropping the built-in skills a normal start
  keeps.
- P2 (R3, fix forward): `crates/goat2-host-core/src/bot/tools.rs` `stop_for_capabilities`
  ignores the persistence result of `queue_cancels_from`, so a host restart can lose a queued
  remote cancel while the capability update reported success.
- P3: capability stops have no own `LatestRunOutcome`; the bot home shows them as interrupted
  with the reason "Stopped: <bot>'s capabilities changed".
- Upstream (pre-existing, not this slice): `crates/goat2-host-core/src/worktree/managed_record.rs`
  identity is device + inode + admin dir; when git re-adds a worktree at the same path and the
  filesystem reuses the freed inode (5 of 30 cycles on ext4 here), a replaced worktree passes the
  identity check and `host_remove_worktree` would remove it.

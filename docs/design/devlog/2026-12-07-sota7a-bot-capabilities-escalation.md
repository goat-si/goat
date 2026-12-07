# SOTA-7A: 6-bit bot session capabilities and escalation guard

## Goal

Every bot session runs under a 6-bit `BotSessionCapabilities` ceiling (personal memory, history,
context awareness, personal skills, personal vaults, chats) that only narrows along
spawn, Slack and peer paths (intersect, never widen). An agent cannot use a more capable thread as
a confused deputy: a message that would escalate capability or runtime mode needs a person's
approval in the local app, and no peer, agent or MCP client can answer that approval.

## Baseline & Audit Evidence

- Implementation branch `goat2_bot_cap6_and_escalation` at `4d7e96b0a5` (19 commits on
  `efccaedd98`), paused on 2026-12-06 with uncommitted partial fixes for two open review findings
  (reported by the paused SOTA-7A thread and its reviewer).
- Review R2 (gpt-6.1-terra xhigh) at `4d7e96b0a5`: FAIL.
  - P1: revoking `personal_vaults` left already-running bots and their children connected to
    user-configured external MCP servers; the gated-start retry reused the same server list.
  - P2: restricted bots (unlinked Slack, bots not owned on this device) got no brief at all, losing
    identity, standing instructions and session/worker rules.
- Finish lane started on `origin/goat2` `834e92c521` (174 commits ahead of the old base).

## Decisions

- Merge, not rebase: `bf82e9da39` merges `4d7e96b0a5` onto `834e92c521`. Upstream had split
  `Actor::handle` into per-area handlers (`msg_part`); the escalation messages
  (`ApprovedInput`, `ResolveEscalation`) and guards were ported into that split, and the
  `approved` escalation argument sits beside upstream's new `child_report` argument on
  `accept_with_ceiling`. The capability `VaultPolicy` threads through upstream's
  `run_with_engine_and_secret_policy` next to the REPL `SecretVaultPolicy`. The peer control gate
  keeps upstream's fail-closed check plus the `human_required` refusal for escalation approvals.
- P1 (`400354d87b`): any capability narrowing stops the bot's running and idle sessions and those
  of its children (children first, `StoppedBy::CapabilitiesChanged`, remote descendants through the
  queued remote cancel), mirroring how a tools narrowing already stops work. Each session records
  the (policy generation, capabilities) it started under; the send gate, the non-gated start and
  `on_started` refuse a session whose policy is stale, and the gated-start retry rebuilds skills
  and external MCP servers under the current capabilities.
- P2 (`400354d87b`): `apply_restricted_brief` gives restricted bot threads their identity,
  standing instructions and session rules, and restricted workers their identity and worker rules
  (`brief::restricted_worker_prefix`), never notes, conversation history or handoff context.
- The pre-existing test
  `switch_blocker_tests::personal_memory_revocation_during_a_running_turn_withholds_shared_memory`
  changed because a revocation now stops the in-flight run: it sends a fresh message after the stop.
  It keeps the shared-memory and notes assertions and now checks that no turn carries shared memory;
  it no longer asserts that the interrupted message is delivered (intended new behavior; the R3
  reviewer agreed).

## Branches & Commits

- Branch `goat2_bot_cap6_and_escalation_finish`: `bf82e9da39` (merge), `400354d87b` (R2 fixes),
  then this devlog entry.

## Verification

- Red-first (observed): with only the tests and the new `StoppedBy` variant applied on
  `bf82e9da39`, `cargo test -p goat2-host-core --lib -- sota7a_r2` failed 3 of 3
  (`sota7a_r2_revocation_stops_bot_and_child_sessions`,
  `sota7a_r2_revocation_during_gated_start_never_delivers_server`,
  `sota7a_r2_unlinked_slack_preserves_instructions_without_personal_context`); with the fix all 3
  pass. The restricted-worker rules assertion failed on the WIP fix alone and passes after
  `restricted_worker_prefix`.
- Review R3 (gpt-6.1-terra xhigh, static) at `400354d87b`: PASS, no P0/P1.
- `cargo check --locked --workspace --all-targets`, `cargo fmt --all --check`,
  `cargo test -p goat2-contracts --test generated` (6 passed), `pnpm -r typecheck` and
  `pnpm check:ratchets`: exit 0 (observed).
- WORKSPACE_TESTS_LINE
- CLIPPY_LINE
- NOT RUN: macOS post-merge host run (this lane ran on Linux).

## Open

- P2 (R3, fix forward): `crates/goat2-host-core/src/core/actor.rs` gated-start retry resets all
  `SessionSkills` when `personal_skills` is off, dropping the built-in skills a normal start
  keeps.
- P2 (R3, fix forward): `crates/goat2-host-core/src/bot/tools.rs` `stop_for_capabilities` ignores
  the persistence result of `queue_cancels_from`, so a host restart can lose a queued remote
  cancel while the capability update reported success.

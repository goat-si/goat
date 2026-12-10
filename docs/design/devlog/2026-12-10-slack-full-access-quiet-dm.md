# Slack full access by default and a quiet main bot DM

## Goal

Two owner-visible fixes on the Slack and bot surface:

1. A linked owner's Slack conversation runs at full access by default: a new owner link, a new
   link code and a request that names no mode. The fences that hold in every mode stay as they
   are (person-only steps, the capability fence on unlinked senders, the once-only ledger for
   sends under the owner's name).
2. A routine end of a Slack conversation never wakes the main bot's model, so the main DM gets no
   "the Slack thread finished, nothing to do" bubble. A restart that cut a Slack conversation
   wakes nothing either. A failure, a blocked report or an outcome the host cannot tell still
   wakes the bot.

## Baseline & Audit Evidence

Baseline `origin/goat2` at `f48419252fd` (2026-12-10). Inferred from reading code at that commit:

- `crates/goat2-contracts/src/slack.rs` `default_unlinked_runtime_mode_ceiling` returned
  `approval-required`.
- `crates/goat2-host-channels/src/slack/auth.rs`: `link_user`, `issue_link_code` and the
  `authorize` fallback for an unnamed mode all used `approval-required`; the SQLite column
  defaults matched. The only production issuer (`slack_runtime/command.rs`, `IssueLinkCode`)
  calls `issue_link_code` with no ceiling, so every stored link carries that default.
- `crates/goat2-host-core/src/channels/slack_runtime/flow.rs` creates each conversation thread as a
  child of the bot's session thread; `core/actor/finish.rs` `child_result_inner` turned every
  child result into a wake input, so every Slack turn end started a model turn on the main DM.
- `core/settle.rs` reported a Slack conversation cut by a restart the same way, and
  `rewake_lost_wait_results` would rewake the bot for a recorded result with no wake input.

## Decisions

- The policy lives on the parent link: `ParentRef.wakePolicy` (`always` | `escalation_only`,
  absent = `always`, open enum). Slack conversation threads are created `escalation_only`.
  `ParentRef` moved to `crates/goat2-contracts/src/parent.rs` with the pure policy logic, which
  keeps `goat2-host-core` inside its line ratchet.
- Escalations that wake: `failed` (this includes a blocked report), `unknown`, and any status
  written by a newer build. Quiet: `completed`, `interrupted`, `interrupted_by_restart`,
  `not_started`. A quiet result is still recorded on the parent as `child.reported` (it clears the
  parent's running-child record, so restart settlement does not report it again).
- Slack conversation threads created before this change carry no policy. Their ids start with
  `thr_slack_` (minted only by `flow.rs`), so they count as `escalation_only` too.
- Stored links and unredeemed codes holding the old default move to `full-access` once per
  registry (`slack_auth_migrations` marker). A ceiling lowered afterwards stays lowered.
  Provenance (observed with `git log -S` on both explicit-ceiling functions): they changed only
  in `78599831b4e` (added) and `e84ca768670` (moved), and neither commit had a caller outside
  tests, so every stored `approval-required` row came from the old default.
- Unlinked workspace senders keep the `approval-required` default (review round 1, P1). The spec
  asked for full access there too, but the capability fence keeps an unlinked sender out of
  personal data, not out of the engine's shell and files. Raising it stays the person's
  per-connection choice in Settings. Owner decision recorded as open below.
- Lost-wait recovery after a restart skips a quiet result only when no parent run was open at
  that line (review round 1, P1). A quiet result recorded during an open run may have been taken
  by a wait that died with the process, so it is rewoken; the cost is one extra wake for a
  conversation that ended while the bot ran and the host then crashed.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_b10-ux-1-2-slack-fullaccess-quiet-dm` | B10-UX-1+2 lane | contracts, Slack auth, child wake gate, tests | see PR (2026-12-10) |

## Verification Proofs

Red first, on the baseline implementation with the new tests:

- `cargo test -p goat2-host-channels --lib -- full_access_tests linked_user_runtime_mode_is_capped`
  with `auth.rs` and `slack.rs` reverted: 4 failed (default ceiling and migration asserts).
- `cargo test -p goat2-host --test core_behaviour conversation` and
  `cargo test -p goat2-host-core --lib quiet_parent` with `finish.rs` and `settle.rs` reverted:
  the restart, rewake and three-conversation tests failed on their wake asserts; the failure
  escalation test passed (it is the control).
- After review round 1: `a_conversation_result_taken_by_a_wait_that_died_is_rewoken` with the
  round 0 `settle.rs`: failed at its rewake assert.

Green results are in the PR description.

## Open Gaps

- Owner decision: should unlinked workspace senders default to full access (spec section 3.2)?
  It needs an engine sandbox for unlinked runs first; until then the default stays
  `approval-required`.
- Slack live progress message (one edited line for turns over 8 s, deleted on the final answer):
  not built here. It needs new helper operations and changes to
  `slack_runtime/agent/stream.rs`, which the spec assigns to the web and activity lane, and the
  `goat2-host-core` line ratchet has 7 lines of room left.
- `[SILENT]` answers on system or child wakes: not built here. The web bot chat renders the answer
  text as is, so a prompt rule that asks for `[SILENT]` would show the marker in the DM until the
  timeline hides silent replies (sibling UI lane).
- One summary for several workers cut by one restart, instead of one wake each: not built here.
- Needs-you questions from a Slack conversation: this change adds no DM line for them. Inferred,
  not checked: they reach the person through the existing attention surfaces and the Slack card.


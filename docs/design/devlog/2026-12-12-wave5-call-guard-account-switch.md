# 2026-12-12: identical tool-call guard and Claude account-switch recovery (Wave 5 PR-070)

## Scope

The owner split Wave 5 PR-070 on 2026-12-12. This PR ships the identical tool-call guard and the Claude account-switch
recovery. `UsageCallKind` side-token accounting waits for #5335: `usage_ledger/ledger_db.rs` persists `UsageEvent`
column by column, so a call kind added only to `types.rs`/`aggregate.rs` would be lost on the database round trip.

## Identical tool calls

- `crates/goat2-engine-api/src/lib/call_guard.rs`: `IdenticalCallTracker` counts consecutive tool calls of one
  turn with the same name and the same JSON input (`serde_json::Value` equality, so object key order does not
  matter). It reports a streak once when the streak reaches `IDENTICAL_CALL_NOTICE_AT` (8). A call id the turn has
  already seen (a re-sent frame, even one with several calls) is not another call, and a different call starts a new
  streak. It only reports: a repeated status
  check while waiting on a build is legitimate, so nothing stops the turn (owner decision B: count, `tracing::warn!`
  and a visible notice, never interrupt).
- `crates/goat2-engine-claude`: each Claude `Turn` owns a tracker, fed from every `tool_use` /
  `server_tool_use` / `mcp_tool_use` block (`engine/inner_messages.rs` `note_identical_call`). The 8th
  identical call logs a warning and completes a `SystemNotice` item (severity `warning`, id
  `<tool id>:repeated-call`): "Claude called `<tool>` 8 times in a row with the same input. It may be stuck in a
  loop; stop the turn if it is not making progress."

## Claude account switch

The earlier detection (`CLAUDE-02`, 2026-12-11) keyed on "allow-account-switch" and "different account ...
resume" text, which the installed Claude CLI 2.1.319 binary does not contain. The binary does contain "OAuth 401: the
login this session is using was refused. The login saved on this machine was not used because it may be a different
account. ..." and "the host's token is for a different account than this machine's". `results::is_account_switch_refusal`
now matches only the CLI's own phrases ("may be a different account", "token is for a different account than this
machine", "created by a different account", "allow-account-switch"), so a tool error about another service's
account does not open a Claude sign-in request. On an error
result that matches, `finish` emits `EngineEvent::AuthRequired` and fails the turn with the same text (owner
decision C). The host then opens a sign-in request, re-probes the provider and keeps the request after the failed run
(`goat2-host-core` `actor/engine_events.rs` `on_auth_required`, `actor/finish.rs`), so signing back in to
the session's account recovers the thread. The usage-limit and generic signed-out paths skip such a result.

## Proofs

- RED (`f13bd6c63a4`, tests only): `cargo test -p goat2-engine-claude --lib parity_2026_12_06`: 12 passed, 2
  failed. `eight_identical_tool_calls_in_a_row_raise_one_warning_and_keep_the_turn` failed with no notice, and
  `different_account_login_refusal_asks_for_sign_in_with_account_guidance` failed with no AuthRequired.
- GREEN: `cargo test -p goat2-engine-api` (90 lib tests, 4 new `call_guard` tests) and `cargo test -p
  goat2-engine-claude --lib` (115 passed) pass. `cargo clippy -p goat2-engine-api -p goat2-engine-claude
  --all-targets -- -D warnings` and `cargo check --workspace --all-targets` exit 0.
- Pre-existing, unrelated: `cargo test -p goat2-engine-claude --test skill_discovery` fails 2 plugin tests
  (`plugins_are_scoped_and_declared_paths_cannot_escape_install`,
  `linked_worktrees_share_project_plugins_only_with_valid_backlinks`) on the base with this PR's source changes
  stashed, on this machine.
- Review round 1 (Codex gpt-6.1-terra, high) on `7524ebff45d`: 0 P0/P1. Both P2s are fixed in the PR head:
  phrase-only matching, with three tool-error texts that must not match, and call ids deduplicated across the turn,
  with a replayed two-call frame test.

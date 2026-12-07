# 2026-12-07 bot context rotation, Antigravity maxTokens, same-model workers

Lane `goat2_bot_context_rotation_and_branching`. Base: origin/goat2 `834e92c521`. Owner brief 2026-12-07
after a live bot log audit: the main bot (`antigravity / gemini-4-hydrogen`) ran 80 turns to 192,757 context
tokens with 0 rotations and 8 cold-cache turns (153,297 uncached tokens after 11 minutes idle); Antigravity
usage carried no `maxTokens`, so the fast tier's 60% guard never applied; multi-step investigation ran inline in
the bot session (one worker in 80 turns).

## Change

- `crates/goat2-engine-acp/src/context_limits.rs`: a usage snapshot takes `max_tokens` from the agent's ACP
  `usage_update.size` first (kept in the engine state; reset when the model changes), else from a model table
  with sources in the module docs: `gemini-4-hydrogen` 1,048,576; `gemini-4-neon` 524,288 (Antigravity's 512K);
  `claude-opus-5-5` 1,000,000 with `auto_compact_threshold` 256,000 (Antigravity compaction clamp, one forum
  report). Unknown models stay `None`. Applied in `antigravity_transcript.rs` (last planner step's model) and
  `engine.rs` `emit_turn_token_usage`.
- `crates/goat2-host-core/src/bot/brief.rs` (v1 `channelBotSessionBrief.ts` sessionRotationDue, ported):
  `context_budget` rotates when used tokens reach min(compaction point - 8,192, 70% of the window, 200,000);
  150,000 when the window is unknown. `idle_cold_context` rotates after the engine idle stop (10 min) when the
  session holds at least min(40,000, 25% of the window). The idle clock is the in-memory last run end, else the
  card's `latestRunCompletedAt` (restart-safe), never earlier than the brief. `session.json` keeps
  `usageAtBrief`; while the card still shows that usage (the previous session's) it is ignored, so a stale gauge
  never rotates the new session again. `bot/mod.rs` logs every rotation (`bot`, `thread`, `reason`,
  `used_tokens`, `max_tokens`).
- `bot/fast_tier.rs`: a fast turn also needs used tokens <= 150,000; new work stems (봐봐, 봐줘, 살펴, 보고서,
  들여다, investigate, inspect, explore, diff, "look into"); `frame_turn` logs the tier.
- `SESSION_RULES`: codebase investigation, shell commands, logs and comparisons always go to a worker that names
  no target model, so it runs on the bot's own model. This moves `rules_fingerprint` (pin updated in
  `core/instructions.rs`): every live bot session rotates once with reason `rules`.
- Same-model inheritance already held (`core/mcp_ops.rs` `child_selection`); now pinned by
  `core/bot_work_kind_tests.rs` `a_bots_workers_inherit_its_exact_model_selection` (passes without a fix).

## Proof

- RED before the fix: `session_turn_usage_carries_the_models_context_window` and
  `usage_update_size_becomes_the_snapshots_max_tokens` (max_tokens None);
  `a_restarted_host_reads_the_idle_clock_from_the_last_run_and_drops_a_cold_large_context` (None at +11 min);
  `look_inspect_and_compare_requests_are_standard_and_chat_stays_quick` ("이거 봐봐" was fast tier);
  `bot_runtime` `a_bot_session_over_its_context_budget_rotates_once_and_a_stale_gauge_never_loops` and
  `a_cold_bot_session_drops_a_large_context_and_keeps_a_warm_or_small_one` (1 start, expected 2).
- GREEN after: `cargo test -p goat2-engine-acp` (lib 546 plus integration binaries), `cargo test -p goat2-host-core
  --lib` (1194 passed, 2 ignored), `cargo test -p goat2-host --test bot_runtime` (101), `--test core_behaviour`
  (294), `cargo fmt --check`,
  `cargo clippy -p goat2-engine-acp -p goat2-host-core --all-targets -- -D warnings`. Linux cc VM.
- Review: `gpt-6.1-terra` xhigh, PASS on `fa440a8671` (no P0/P1). P2 fixed forward: ACP context size kept across a
  model change. P2 left: Codex `used_tokens` falls back to the cumulative total when `last` is missing
  (`goat2-engine-codex/src/usage.rs`); a new session reporting exactly the old used and total tokens would be
  taken for the stale gauge; a pre-turn `usage_update` can be held by the generic wake path on registry agents.
- NOT RUN: live Antigravity session check of `usage_update.size` (no agy here), macOS host run, load/flake proof.

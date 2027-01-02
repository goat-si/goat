# Claude Same-Turn Resumption, Billing/HTTP-400 Limit Classification & Post-Login Cooldown Clear

- **Date:** 2027-01-02
- **Branch:** `feat/claude-pause-turn-resumption-and-limits` (base `926123a41d`)
- **Work class:** C3 (shared `AccountSignal` classification, Claude engine turn continuation & mid-stream limit handling, provider cooldown clearing)

## Decisions & Architecture

1. **Opt-in same-turn resumption (`resumption-2026-10-08`)** — `crates/goat2-engine-claude/src/engine/resumption.rs`
   - Default off; opted in via `ClaudeEngineOptions::same_turn_resumption`, `GOAT_CLAUDE_SAME_TURN_RESUMPTION`, or `--settings {"sameTurnResumption": true}` (disabled for confined/strict-MCP sessions).
   - Injects `anthropic-beta: ...,resumption-2026-10-08` via `ANTHROPIC_CUSTOM_HEADERS` (last-entry wins, coalescing duplicate `anthropic-beta` lines and deduplicating tokens).
   - Continues up to `MAX_SAME_TURN_CONTINUATIONS = 3` times on `pause_turn` (allowing open `server_tool_use` rows), `max_tokens`, or server timeout (`terminal_reason` timeout / HTTP 408/504/524 / timeout error text).
   - Stitches live `TextDelta` streams and assistant snapshots (including delta-only mid-stream timeouts without snapshots) into one logical assistant message item id; emits the cap warning after `FinalAnswer`; preserves `FinalAnswer` phase on unstarted-continuation EOF; ignores unrelated background wakes (`!prompt_started`) and flushes stitched prefix on steer abort.

2. **`enforced_spend_limit_reached` & HTTP 400 limit promotion** — `crates/goat2-engine-api/src/lib/account_signal.rs`, `crates/goat2-engine-claude/src/engine/results.rs`, `crates/goat2-engine-claude/src/engine/inner_account.rs`, `crates/goat2-host-engines/src/providers/account_health.rs`
   - `enforced_spend_limit_reached` maps to `AccountErrorCode::SpendLimit` -> terminal `AccountClosedReason::BillingRefused` (`retryable: Some(false)`, `BILLING_GUIDANCE`, zero `UsageLimited` emission), even on HTTP 429/400/403; non-API failures merely quoting the phrase are ignored.
   - HTTP 400 responses promote to `AccountErrorCode::RateLimit` (`AccountClosedReason::RateLimited`) strictly when an absolute future reset timestamp (RFC3339 or Unix epoch) is paired with usage/rate-limit evidence or a dedicated usage-limit reset field — never on relative waits (`try again in ...`), generic validation errors, or billing errors.

3. **Immediate post-login cooldown clear & mid-stream pool failover** — `crates/goat2-host-engines/src/providers/{account_health.rs,account_select.rs,refresh.rs,usage.rs}`, `crates/goat2-engine-claude/src/engine/{inner_messages.rs,inner_system.rs,inner_process.rs}`
   - `CooldownBook::clear_cooldowns_on_login` / `account_select::clear_cooldowns_in` clears all blocked, active, and expired cooldowns and advances `usage_epochs` across both in-GOAT login (`forget_usage`) and external login (`note_sign_in` + `refresh.rs` `renewed_epoch` propagation).
   - Real model output resets sticky `usage_limit` / `usage_limit_emitted` / `billing_failure` latches so mid-stream usage limits (via `stream_event(error)`, `result`, or EOF) emit fresh `AccountSignal` + `UsageLimited` for pool failover, and billing EOF emits `AccountSignal` (`SpendLimit` / `BillingRequired`).

## Review Rounds (codex / `anthropic/claude-opus-5-6`)

- **Round 1 (`d9c5814fe3` -> `65432fa0aa`):**
  - **P1-1:** Restricted HTTP 400 promotion to absolute future timestamps + usage-limit evidence or dedicated limit-reset keys; added negative tests for relative waits and quoted `resetsAt`.
  - **P1-2:** Accumulated `streamed_text` across delta-only mid-stream timeouts and reset `bound_stream` on every continuation; added delta-only timeout tests.
  - **P1-3:** Tracked `ToolCall.is_server_tool` so `pause_turn` continues with open `server_tool_use` blocks; added `pause_turn` server-tool test.
  - **P2-1..6 & P3-1..5:** Cleared recovered billing latches; kept quoted spend-limit strings from blocking accounts; guarded stitch against `!prompt_started` wakes and steer aborts; settled unstarted continuations before exit flush; wired `clear_cooldowns_in` + `renewed_epoch` on external login (removing unused wrapper); emitted `AccountSignal` on billing EOF; fixed duplicate env/header merging and cap-notice ordinal.
- **Round 2 (`65432fa0aa` -> final head):**
  - **P1 (delta-only stop/fail with resumption off):** Gated `streamed_text` accumulation on `same_turn_resumption_enabled`, and stopped `restore_stitch` from promoting unanchored delta-only text into a `Completed` `Commentary` item so host `finish.rs` preserves interrupted streams and `last_answer`. Added regression test (`delta-abort`).
  - **P2-1 & P2-2:** Flushed an earlier `held_text` block as `Commentary` when a later block times out mid-stream; kept `stitch` intact when `held_text` belongs to an unrelated wake.
  - **P3:** Force-added this devlog (`git add -f`) into the branch.

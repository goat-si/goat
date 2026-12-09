# Memory v2.7: Pressure Dream and cost-ranked Tier 1 model selection

## Goal

Two Memory v2.7 improvements on top of #4740 (`1449f5b7be`), class C3 (dream pipeline, shared
dream types, one host wiring point):

1. **Pressure Dream (zero-LLM Tier 0).** When shared L1 (`USER.md` / `MEMORY.md`) reaches 80% of
   its prompt slot budget on turn settlement or on an L1 write, admit a lightweight dream that skips
   the 24h / min-sessions / backlog gates, is spaced at least 1 hour apart (persisted in
   `.dream/cursor.json` and checked against an in-process monotonic clock), is single-flight, and
   runs Tier 0 dedup + budget demotion only (0 provider calls, works offline with 0 providers).
2. **Cost and context-window Tier 1 ranking.** In the `Auto` ladder, drop non-chat model IDs, drop
   models whose known context window is below 131,072 tokens, and rank the rest by lowest known
   input cost, falling back to a lightweight keyword preference when pricing is unknown. Every
   existing Tier 1 fail-closed invariant stays.

## Baseline

`origin/goat2` at `24ce2b1db0fabc27ed6b2e01fd559231a41f2b3b` (2026-12-09).

Observed before edits:

- `crates/goat2-host-memory/src/memory/dream/stores.rs` `DreamCursor::should_auto_dream` admits a run
  only on backlog drain or the 24h + min-sessions cadence; nothing reacts to L1 size.
- `crates/goat2-host-memory/src/memory/service/background.rs` `on_session_run_completed` is the
  turn-settlement hook (counts sessions, enqueues extraction); it never looks at L1.
- `crates/goat2-host-memory/src/memory/dream/model_tier.rs` `is_lightweight_model_id` matches
  substrings, so `gemini-2.5-pro` counts as lightweight ("mini" inside "gemini"); `pick_lightest_model`
  never filters embedding / speech / image / moderation / rerank IDs and has no cost or context input.
- `goat2_contracts::ServerProviderModel` carries no pricing or context window, so
  `dream_candidates_from_provider_entries` can only pass `cost_rank: None`.

## Plan

### Unit 1: pure pressure logic (`crates/goat2-memory/src/l1_pressure.rs`, new)

- `L1_PRESSURE_THRESHOLD_PERMILLE = 800`, `PRESSURE_DREAM_SPACING = 3600 s`.
- `l1_slot_char_budget(path)`: `USER.md` -> `MEMORY_USER_L1_MAX_CHARS` (2,000), `MEMORY.md` ->
  `MEMORY_RULES_L1_MAX_CHARS` (2,500), anything else `None`.
- `measure_l1_pressure(path, content) -> Option<L1Pressure>` with chars, bytes and
  `permille = max(chars * 1000 / char_budget, bytes * 1000 / MEMORY_L1_FILE_MAX_BYTES)`. Raw file
  chars are measured, the same quantity Tier 0 demotion compares (`l1_plan.rs:237`); raw >= the
  filtered slot body, so pressure fires no later than the slot would overflow.
- `pressure_spacing_ok(now, persisted_last, monotonic_since_last, spacing) -> bool`: true only when
  (a) the persisted timestamp is absent, at least `spacing` old, or implausibly far in the future
  (`> now + spacing`, a clock that jumped and came back), and (b) the in-process monotonic elapsed
  time since the last admission is absent or at least `spacing` (a wall-clock rollback inside one
  process cannot re-admit early).

### Unit 2: Pressure Dream run mode (`crates/goat2-host-memory`)

- `DreamCursor.last_pressure_dream_at: Option<String>` (`serde(default)`, skipped when `None`;
  older cursors load unchanged).
- `TransactionalDreamOptions.pressure_only: bool` (default `false`). In
  `dream/transaction.rs`, when set, after the single-flight `running` flag and the leader check:
  - re-check spacing under the flag; on fail return note `pressure_spacing_not_met`;
  - persist `last_pressure_dream_at = now` to the cursor **before** any work, so a crash or restart
    mid-run cannot re-admit within the hour;
  - skip the `should_auto_dream` gate, skip episodic collection (no entries), skip
    `run_optional_semantic_tier` entirely (neither the provider pool nor the consolidator is called),
    report `executed_tier = Tier0Deterministic` with `fallback_reason = "pressure_dream_tier0_only"`;
  - L1 staging, claim gate, `require_l1_approval`, archive proofs and crash staging run unchanged;
  - at commit, advance only `dream_epoch`: leave `last_dream_at`, `completed_sessions_since_dream`,
    backlog / stall / traversal state untouched, and skip episodic retention pruning;
  - note `pressure_dream`.
- `MemoryService::run_transactional_dream_at(opts, now)` (`run_transactional_dream_now` delegates).
- `MemoryService::run_pressure_dream_if_due(now) -> PressureDreamOutcome` (`Skipped(reason)` or
  `Ran(result)`): memory and dreaming enabled, measure both L1 files, threshold, persisted +
  monotonic spacing, then run with `pressure_only`, `require_l1_approval` from settings,
  `DeterministicOnly` policy. The monotonic admission instant is recorded only when a run was
  admitted (not when skipped for `already_running`).
- `MemoryService::maybe_trigger_pressure_dream()`: no-op unless the transactional dream scheduler is
  started (production boot starts it; unit tests that do not start it see no background writes); a
  `pressure_inflight` flag makes it single-flight; spawns `run_pressure_dream_if_due(Utc::now())` on
  the current runtime through a `Weak` self reference (`Arc::new_cyclic` in `open_internal`).
- Triggers: `on_session_run_completed` (non-incognito), and `write_file_v2` / `remember` when the
  written path is `USER.md` or `MEMORY.md`. Dream commits use `write_family_v2`, which does not
  trigger, so a dream never re-triggers itself.

### Unit 3: Tier 1 ranking (`dream/model_tier.rs`)

- `DreamModelDescriptor` gains `context_window_tokens: Option<u64>` and
  `input_cost_micros_per_mtok: Option<u64>` (`serde(default)`), plus `Default`.
- `is_chat_model_id(id)`: token-based (split on non-alphanumerics, lowercase); rejects tokens
  starting with `embed`, `rerank`, `transcri`, `moderation`, and tokens equal to `tts`, `stt`,
  `whisper`, `speech`, `image`, `images`, `audio`, `dall`, `imagen`, `realtime`.
- `DREAM_TIER1_MIN_CONTEXT_TOKENS = 131_072`: a known smaller window is ineligible; unknown passes.
- `is_lightweight_model_id` becomes token-based (`mini`, `nano`, `flash`, `lite`, `haiku`, `fast`,
  `small`, `tiny`, `light`, `turbo`, `highspeed`) so `gemini` no longer matches `mini`.
- Rank key over eligible models: `(cost unknown, cost, not lightweight, cost_rank, id)`.
- `Auto`: the active provider stays preferred; its best eligible model wins, and the active model is
  reused only when it is itself eligible. Otherwise all authorized providers' eligible models are
  ranked together (ties broken by provider order). New reasons `active_provider_lowest_cost` /
  `authorized_pool_lowest_cost` when known cost decided; existing reasons otherwise. No eligible
  model -> Tier 0 `no_eligible_model_in_authorized_pool`. `Pinned` (explicit user choice) unchanged.
- Untouched: consent store and `authorized_providers`, `driver_supports_tool_disabled_text_generation`
  allowlist, empty temp `cwd`, schema / claim-diff / archive validation, silent Tier 0 fallback.

### Unit 4: host wiring (`crates/goat2-host-core/src/core/host_services.rs`, net <= 0 lines)

- `dream_candidates_from_provider_entries_with_metadata(entries, meta: impl Fn(&str) -> DreamModelMetadata)`
  in goat2-host-memory (the old function delegates with unknown metadata).
- `HostDreamProviderPool` passes a closure: input cost from the host's pinned offline pricing table
  (`providers::usage_ledger::pricing::lookup_pricing`, USD per million -> micro-USD), context window
  from `goat2_engine_acp::context_limits::model_limits`. Offset the added lines inside the same memory
  block so `host-core-src-lines` does not grow.

## Verification plan (red first)

Red tests written before production code, observed failing on the baseline:

- `red_first_pressure_dream_admits_over_80_percent_without_idle_gates` (USER.md at ~85% with an
  ordered duplicate, cursor just dreamed, 0 sessions -> dedup committed, 0 pool / consolidator calls).
- `red_first_pressure_dream_spacing_persists_across_restart` (second run within 1 h refused after
  reopening the service; allowed at +1 h).
- `red_first_pressure_dream_leaves_backlog_cursor_untouched`.
- `red_first_tier1_skips_non_chat_and_small_context_models`, `red_first_tier1_ranks_by_input_cost`,
  `red_first_gemini_pro_is_not_lightweight`.
- Pure unit tests for `l1_pressure` (threshold, byte cap, spacing incl. clock rollback / future stamp).

Gates: `cargo fmt --check`; `cargo clippy --all-targets --locked -p goat2-memory -p goat2-host-memory
-p goat2-host-core -- -D warnings`; `cargo test --locked -p goat2-memory -p goat2-host-memory`;
`cargo test --locked -p goat2-host-core memory`; `pnpm check:ratchets`;
`node scripts/check-discipline.ts origin/goat2 HEAD`; independent C-gate review.

## Decisions

(filled in during Build)

## Verification proofs

(filled in during Check)


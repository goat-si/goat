# Antigravity Model Context Window Limits

## Goal

Ensure Antigravity models in the provider catalog and ACP session token usage snapshots report
accurate context windows so `Gemini Neon` no longer displays `512K`, missing models (`Gemini
Carbon`, `Gemini Helium`, `Orchestrator (Neon)`, `Orchestrator (Carbon)`, `Claude Sonnet 5.5`,
Enterprise Gemini models) populate accurate context limits, and live `_meta` context window fields
take precedence over static fallbacks whenever an ACP runtime advertises them.

## Baseline & Audit Evidence

- **Baseline commit:** `4667088624` (`origin/goat2`, 2026-12-29)
- **Root cause (observed in code at `4667088624`):**
  - [`crates/goat2-engine-acp/src/context_limits.rs`](../../../crates/goat2-engine-acp/src/context_limits.rs):
    `KNOWN` hardcoded `("gemini-4-neon", 524_288, None)` and `fallback_frontier_limits` hardcoded
    `("neon", 524_288)` from 2026-12-07 docs; `gemini-4-carbon`, `gemini-helium`, `gemini-4-argon`,
    `gemini-pro-orchestrator`, `claude-sonnet-5-5`, and Enterprise Gemini 3.x models were absent.
  - [`crates/goat2-engine-acp/src/agents/antigravity_account_models.rs`](../../../crates/goat2-engine-acp/src/agents/antigravity_account_models.rs):
    `build_models_with_runtime` assigned `capabilities.context_window_tokens` directly from
    `crate::context_limits::model_limits(&value).max_tokens` without checking live ACP `_meta`.
  - [`crates/goat2-engine-acp/src/agents/antigravity_transcript/tests.rs`](../../../crates/goat2-engine-acp/src/agents/antigravity_transcript/tests.rs)
    and [`crates/goat2-host-bot/src/bot/brief/tests/prompts_and_memory.rs`](../../../crates/goat2-host-bot/src/bot/brief/tests/prompts_and_memory.rs)
    referenced the old `524_288` limit for `gemini-4-neon`.
- **Live empirical probe (`agy acp` 1.6.5, observed 2026-12-29):**
  - Inspected raw `session/new` (`models`, `configOptions`) and alternated `session/set_config_option`
    between Gemini and Claude models (avoiding `agy acp`'s unchanged-size deduplication) to capture
    live `usage_update.size` for every account model.
  - Raw `session/new` in `agy` 1.6.5 carries no `_meta` context-window fields on `configOptions`
    choices or `models.availableModels`.

### Verified Context Window Table

| Model / Family | Context Window (tokens) | Auto-Compact Threshold | Source |
| --- | ---: | ---: | --- |
| `gemini-4-neon` (and `-low`/`-medium`/`-high`/`-xhigh`) | `1_048_576` | `None` | Observed live `agy acp` 1.6.5 `usage_update.size` + DeepMind Gemini 4 model cards (supersedes stale 512K bullet in `antigravity.google/docs/models.md`) |
| `gemini-4-carbon` | `1_048_576` | `None` | Observed live `agy acp` 1.6.5 `usage_update.size` + DeepMind model card |
| `gemini-helium` | `1_048_576` | `None` | Observed live `agy acp` 1.6.5 `usage_update.size` + DeepMind model card |
| `gemini-4-hydrogen` | `1_048_576` | `None` | Observed live `agy acp` 1.6.5 `usage_update.size` + DeepMind model card |
| `gemini-pro-orchestrator-neon` | `1_048_576` | `None` | Observed live `agy acp` 1.6.5 `usage_update.size` |
| `gemini-pro-orchestrator` | `1_048_576` | `None` | Observed live `agy acp` 1.6.5 `usage_update.size` |
| `claude-opus-5-5` | `1_000_000` | `Some(256_000)` | Observed live `agy acp` 1.6.5 `usage_update.size` + `goat2-engine-claude` catalog |
| `claude-sonnet-5-5` | `1_000_000` | `Some(256_000)` | Observed live `agy acp` 1.6.5 `usage_update.size` + `goat2-engine-claude` catalog |
| `gemini-4-helium`, `gemini-4-argon`, `gemini-3.8-flash`, `gemini-3.7-flash`, `gemini-3.6-flash`, `gemini-3.1-pro` | `1_048_576` | `None` | Documented (`antigravity.google/docs/business/models.md` + Google DeepMind model cards) |
| `claude-opus-5-6`, `claude-sonnet-5-6`, `claude-fable-5-2` | `1_000_000` | `Some(256_000)` | Existing `goat2-engine-claude` catalog baseline |
| Future `gemini-5+` (`hydrogen`/`neon`/`carbon`/`helium`/`argon`) | `1_048_576` | `None` | Day-0 previous-generation inheritance (`fallback_frontier_limits`) |

## Decisions

1. **Prefer live `_meta` before static fallback (`antigravity_account_models.rs`):** Parse
   `contextWindowTokens`, `contextWindow`, `maxContextWindow`, `maxInputTokens`, `inputTokenLimit`
   (and snake_case equivalents) from `configOptions` choice `_meta`, then `session_models` `_meta`,
   rejecting `0`, non-integers, and values above `goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER`
   so wire serialization (`safe_u64_opt`) cannot fail. Fall back to
   `crate::context_limits::model_limits(&value).max_tokens`.
2. **Harden `KNOWN` suffix checks (`context_limits.rs`):** Apply `has_safe_context_suffix` to
   `KNOWN` prefix matches as well as `fallback_frontier_limits`, preventing modality/tier variants
   such as `gemini-4-carbon-lite`, `gemini-helium-lite`, or `gemini-3.1-pro-image` from inheriting
   text-model context windows.
3. **Strict file disjointness:** Confine changes to `context_limits.rs`,
   `antigravity_account_models.rs`, affected tests, and this devlog; leave `probe_models.rs`,
   `antigravity_account.rs` persistence, and driver-scoped `context_limits` for follow-up slices.

## Cross-Model Review (Codex `anthropic/claude-opus-5-6`, `high`)

- **Result:** `0 P0`, `0 P1`, `3 P2`, `4 P3`.
- **Addressed before PR:**
  - `P2-1` (`MAX_SAFE_WIRE_INTEGER` upper bound in `context_window_from_meta` + serialization regression test).
  - `P3-1` (`has_safe_context_suffix` applied to `KNOWN` prefix matches + negative tests).
  - `P3-2` (source comments distinguish directly probed `agy acp` 1.6.5 IDs from documented Enterprise/alias IDs).
- **Tracked for follow-up:**
  - `P2-2`: Cache `availableModels._meta` context windows per profile across `config_options_updated` (no live impact on `agy` 1.6.5 today since it omits `_meta`).
  - `P2-3`: Scope Antigravity-specific compaction defaults by ACP driver in `engine/turn.rs`.
  - `P3-3`: Share `_meta` context window parsing with `probe_models.rs`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `feat/acp-antigravity-context-limits` | ACP Antigravity context limits lane | `goat2-engine-acp` context limits + live `_meta` preference + tests | Based on `4667088624` (2026-12-29) |

## Verification Proofs

- **Red-first regression proof:** Added updated/new assertions in `context_limits::tests`,
  `antigravity_account::tests`, and `antigravity_transcript::tests` before editing production code;
  `cargo test --locked -p goat2-engine-acp --lib -- antigravity_models_report_their_context_window build_models_populates_live_antigravity_context_windows_and_prefers_meta session_turn_usage_carries_the_models_context_window`
  failed with `0 passed; 3 failed` (`gemini-4-neon` returned `524_288` instead of `1_048_576`).
- **Green verification (post-fix + post-review polish):**
  - `scripts/disk-preflight.sh` -> exit 0 (629 GB free, kache 2.4.0 ok).
  - `cargo test --locked -p goat2-engine-acp` -> exit 0 (967 lib unit tests + all integration tests passed, 0 failed).
  - `cargo test --locked -p goat2-host-bot prompts_and_memory` -> exit 0 (17 passed, 0 failed).
  - `cargo clippy --locked --all-targets -p goat2-engine-acp -p goat2-host-bot -- -D warnings` -> exit 0.
  - `cargo fmt --all -- --check` -> exit 0.
  - `pnpm check:ratchets` -> exit 0.
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> verified on committed head.
  - `.dSYM` count in `target/debug/deps`: `0`.
  - Modified production `.rs` line counts: `context_limits.rs` (`355` lines <= 1,000),
    `antigravity_account_models.rs` (`504` lines <= 1,000); `crates/goat2-host-core/src` diff: `0` lines.
- **NOT RUN:** `cargo test --workspace` (scoped crate suites ran instead), web/desktop/mobile UI
  builds and browser/simulator screenshots (no UI or native app files modified).

## Open Gaps

- Follow-up (`P2-2`, `P2-3`, `P3-3` from Opus 5.6 review): persist `_meta`-discovered context
  windows across `config_options_updated`, share the bounded `_meta` context parser with
  `probe_models.rs`, and scope Antigravity-specific compaction thresholds by ACP driver.

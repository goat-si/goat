# Engine & Browser-Adapter P0/P1 Reliability Hardening (Aside, Claude, Codex)

- **Branch:** `fix/ade-aside-claude-codex-hardening`
- **Base (`origin/goat2`):** `a83b2e181117288789f6011d8406360c98ea633a`
- **Work Class:** C4 (Claude strict-MCP / bot-API / text-generation confinement boundaries; C3 browser adapter and Codex protocol fallbacks)

## 1. 4-Layer Vertical Wiring Table

| Layer | Files / Symbols | Contract & Wiring |
|---|---|---|
| **1. Contracts / Protocol / Wire** | `crates/goat2-engine-codex/src/protocol/client.rs` (`ThreadForkParams`, `ThreadOptions::fork_params`), `crates/goat2-engine-codex/src/retry.rs` (`is_model_provider_mismatch`), `crates/goat2-engine-api/src/lib/session.rs` (`TextCompletionIsolation` unchanged), `crates/goat2-host-screen/src/screen/engines/routing.rs` (`EngineSelection::Default = Builtin` unchanged) | Extended `ThreadForkParams` with optional `runtime_workspace_roots`, `approval_policy`, `sandbox`, `config`, `developer_instructions`, and `ephemeral` (`skip_serializing_if = "Option::is_none"`, matching pinned `schema/codex-0.167.0/v2/ThreadForkParams.json`). Added `is_model_provider_mismatch(&RpcError)` with structured `error.data` precedence over message text so `modelProviderPolicyConflict` and `modelProviderNotConfigured` fail closed. |
| **2. Engine / Adapter Core** | `crates/goat2-host-screen/src/screen/engines/aside.rs` (`COLD_DIAGNOSIS_BUDGET`, `DIAGNOSIS_BUDGET`, `with_budgets`, `diagnose`, `run`, `send`, `read_page_value`), `crates/goat2-engine-claude/src/launch/build.rs` (`build_strict_mcp_launch`, `build_bot_api_confined_launch`), `crates/goat2-engine-claude/src/text_generation.rs` (`attempt_args`, `isolation_of_args`, `enforce_text_generation_settings`, `run_attempt`), `crates/goat2-engine-codex/src/engine/start.rs` (`open_initialized_thread`), `crates/goat2-engine-codex/src/probe/models.rs` (`REASONING_LABELS`, `model_from_codex`) | (1) Aside JS `out()` bounds serialized UTF-8 JSON `<= 28672` bytes (under the 32 KiB stdout cap) via surrogate-safe binary-search slicing with `truncated: true` and URL-last trimming; `ReadPage` slices by code points in REPL scope, tracks pre-redaction char counts, and preserves `truncated: true` on minimal fallbacks; `diagnose()` separates `COLD_DIAGNOSIS_BUDGET` (6s) from warm `DIAGNOSIS_BUDGET` (2s). (2) Claude confined/tool-free launches harden `--disallowedTools`, flag-tier `permissions.deny`, and built-in MCP env switches (`ENABLE_CLAUDEAI_MCP_SERVERS=false`, `CLAUDE_CODE_AUTO_CONNECT_IDE=0`, `CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL=1`); `isolation_of_args` requires `--disallowedTools` blocking `mcp__*` alongside `--strict-mcp-config` and no `--mcp-config` for `is_tool_free()`. (3) Codex `open_initialized_thread` falls back to `thread/fork` with `thread.fork_params()` on `modelProviderMismatch` and rejects blank forked thread IDs; `probe/models.rs` adds `("persistent", "Persistent")` to `REASONING_LABELS` and keeps `supports_reasoning = (!efforts.is_empty() || persistent).then_some(true)`. |
| **3. Host / Orchestration Consumer** | `crates/goat2-host-core/src/core/actor/started.rs`, `crates/goat2-host-screen/src/screen/engines.rs`, `crates/goat2-engine-claude/src/engine/inner_control.rs` (all verified unchanged) | Forked Codex thread ID flows cleanly through `EngineHandle.engine_ref` while paused persistence-mode resume guards continue to fail closed. `AsideEngine::new` adopts 6s cold / 2s warm probe budgets while `Default=Builtin` stays unchanged. Claude `generate_isolated` enforces hardened `isolation_of_args().is_tool_free()` at launch admission. |
| **4. Verification / Tests / Docs** | `crates/goat2-host-screen/src/screen/engines/aside_tests.rs`, `crates/goat2-engine-claude/src/launch/build.rs`, `crates/goat2-engine-claude/src/text_generation.rs`, `crates/goat2-engine-codex/src/engine/resume_fallback_tests.rs`, `crates/goat2-engine-codex/src/probe/tests.rs` | Fail-first red -> green tests across all 3 crates, plus `cargo fmt --check`, `cargo clippy --all-targets -D warnings`, `pnpm check:ratchets`, and `node scripts/check-discipline.ts`. |

## 2. Independent Audits (A-Gate & C-Gate)

- **A-Gate Review (`antigravity/gemini-4-neon`, `thought_level: "high"`):** Flagged 4 P1 design/ratchet refinements before Phase B, all incorporated:
  1. Capture pre-redaction text char count before `redact_page_fields` so `nextOffset` cannot drift; preserve `js_truncated` on minimal fallback; trim `text`/extra and `title` to `""` before touching `url` (keeping scheme+host+path prefix for `landed_refusal`); run `Array.from` slicing in REPL scope after `tab.evaluate(...)` returns.
  2. Enforce structured `error.data` type precedence in `is_model_provider_mismatch` against pinned `ModelProviderError.json` so `modelProviderPolicyConflict` and `modelProviderNotConfigured` never fall through to message matching.
  3. Keep `crates/goat2-engine-codex/src/protocol/client.rs` under the 1,000-line production ratchet by placing new fallback/params tests in `crates/goat2-engine-codex/src/engine/resume_fallback_tests.rs`.
  4. Include `mcp__claude-in-chrome__*` in `build_strict_mcp_launch` deny lists, defensively handle malformed user `--settings` without `.unwrap()`/`.expect()`, and stop `--disallowedTools` value parsing at subsequent `--` flags.
- **C-Gate Review (`antigravity/gemini-4-neon`, `thought_level: "high"`, `runtimeMode: "full-access"`):** Verdict **`APPROVE`** on `1c5ccbeeda` (0 P0/P1 findings; independent verification of diff, security boundaries, pinned schema compliance, clean-room discipline, and ratchets).

## 3. Commits & Verification

- `6f65207830` — `fix(screen): bound Aside JS payload under 32 KiB and separate cold probe budget`
- `45c7f759c3` — `fix(claude): harden strict-MCP, bot-API, and text-generation isolation against built-in MCP tools`
- `1c5ccbeeda` — `fix(codex): auto-fork thread/resume on modelProviderMismatch and label persistent reasoning effort`

### Red -> Green Evidence
- **Aside (red):** `huge_page_text_and_dom_fields_stay_valid_json_under_32kib_cap` failed with `NoAnswer`, `cold_probe_survives_past_warm_diagnosis_budget_while_warm_probe_times_out_at_2s` failed at the 2s warm budget, and `read_page_value_preserves_js_truncated_flag_even_on_minimal_fallback` failed with `Bool(false)`.
- **Claude (red):** `strict_mcp_launch_blocks_builtin_mcp_servers_while_preserving_allowed_goat_tools` failed (`missing mcp__claude_ai_* in --disallowedTools`) and `strict_mcp_config_alone_is_not_tool_free_without_disallowed_mcp_wildcard` failed (`without_disallow.mcp_servers` was `false`).
- **Codex (red):** `resume_model_provider_mismatch_falls_back_to_thread_fork_preserving_config`, `resume_mismatch_under_bot_api_confinement_preserves_full_lockdown_on_fork`, `fork_failure_and_empty_fork_thread_id_surface_clean_errors`, and `persistent_reasoning_effort_label_and_model_capabilities_are_preserved` all failed before implementation.

### Fresh Verification (Green)
- `cargo fmt --check`: pass (exit 0)
- `cargo test --locked -p goat2-host-screen --lib -- aside::tests:: routing::tests:: cli_adapter::tests::`: 54 passed, 0 failed, 1 ignored (`live_aside_round_trip` opt-in live test)
- `cargo test --locked -p goat2-engine-claude --lib -- strict_mcp_launch_tests bot_api_confined_launch_tests text_generation::tests bot_api_confinement_tests`: 12 passed, 0 failed
- `cargo test --locked -p goat2-engine-codex --lib -- resume_fallback_tests bot_api_confinement_tests persistent_reasoning_effort_label retry::tests`: 19 passed, 0 failed
- `cargo test --locked -p goat2-engine-codex --test fork`: 7 passed, 0 failed
- `cargo clippy --locked -p goat2-host-screen -p goat2-engine-claude -p goat2-engine-codex --all-targets -- -D warnings`: pass (0 warnings)
- `pnpm check:ratchets`: pass (0 raises; `rust-file-lines-over-1000` 133/134, `rust-production-unwrap-expect` 1902/1943, `goat2-host-src-lines` 14326/14339, `file-lines-over-1000` 0/0, `recessed-precision-web-invariants` 0/0)
- `node scripts/check-discipline.ts origin/goat2 HEAD`: `discipline: 0 finding(s)`

### NOT RUN
- Live `aside` desktop/CLI round-trip test (`live_aside_round_trip`, requires signed-in Aside app on host).
- Live Claude CLI and Codex `app-server` end-to-end binary invocations.
- Full workspace / whole-package Rust & JS/TS test sweeps (deferred to remote PR CI per owner directive).

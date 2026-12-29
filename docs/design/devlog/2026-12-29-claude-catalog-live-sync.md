# Claude Catalog Live Sync (`claude 2.1.358`)

## Goal
Eliminate confirmed live-probe drift between Claude Code (`claude 2.1.358`) and GOAT 2's Claude model inference, live `initialize.models` reconciliation, and bundled static manifest, while keeping offline defaults and cross-crate catalog contracts intact.

## Baseline & Audit Evidence
- **Baseline:** `fe74019ce3` (`origin/goat2`, 2026-12-29)
- **Reported live drift (lane brief, `claude 2.1.358`):**
  1. `crates/goat2-engine-claude/src/model_infer.rs:195-204,362-366`: `Haiku >= 5.5` inferred `200_000` context window instead of `1_000_000` (contradicting `crates/goat2-engine-claude/data/model-manifest.claudeAgent.json:806` and live 1M context).
  2. `crates/goat2-engine-claude/src/models.rs:285-336`, `crates/goat2-engine-claude/src/probe/version.rs:146-226`, `crates/goat2-engine-claude/src/catalog.rs:315-356`: `merge_reported_models` skipped already-known manifest slugs, masking live `supportsFastMode`, `supportsAdaptiveThinking`, `supportedEffortLevels`, and `supportsThinkingOff` updates; `manifest_models` never populated `supports_adaptive_thinking`; `catalog::compile` dropped live-added `fastMode` and live-expanded canonical effort levels on known manifest models.
  3. `crates/goat2-engine-claude/data/model-manifest.claudeAgent.json:458-464,851-878`: `claude-opus-5-5` and `claude-sonnet-5-5` were still marked `"status": "current"` despite being superseded by 5.6 (live `overflow: true`); `opus-4-7` still carried a stale `"effortMap": { "xhigh": "max" }` remap despite native `["low","medium","high","xhigh","max"]` support on `claude 2.1.358`.
- **Observed cross-crate pin (code audit on `fe74019ce3`):**
  - `crates/goat2-host-cloud/src/drivers/claude/tests.rs:188-190` pinned `claude-opus-4-7` `effort: "xhigh"` -> `--effort=max` via `goat2_engine_claude::catalog::resolve`. Updated to assert `claude-sonnet-4-6` `max -> high` (existing `effortMap`) alongside native `claude-opus-4-7` `xhigh -> xhigh`.

## Decisions
1. **Haiku >= 5.5 generation inheritance (`model_infer.rs`):** Included `ClaudeFamily::Haiku` (`version_key() >= (5, 5)`) in `inherits_native_1m_generation` and removed the stale `200_000` branch. Pre-5.5 Haiku (`claude-haiku-4-5`) remains excluded.
2. **Live capability reconciliation (`model_infer.rs`, `models.rs`):** Added `LiveModelCaps` aggregation (alias rows overlaid by direct rows, never clobbering manifest values when live fields are `None`) and `apply_live_capabilities` inside `reconcile_live_catalog`. Preserves non-Claude custom/gateway effort shapes, keeps `ultracode` only when `xhigh` remains in live effort levels, and guards `[1m]` context inflation so a deduplicated `[1m]` sibling row never inflates a plain non-1M slug.
3. **Offline adaptive thinking (`probe/version.rs`):** Derived `supports_adaptive_thinking = Some(true)` when unset and the manifest `effort` descriptor carries `"ultrathink"` in `prompt_injected_values`, leaving non-adaptive models (`claude-opus-4-5`, `claude-haiku-4-5`) unset offline.
4. **Catalog compilation (`catalog.rs`):** Preserved explicit canonical `CLAUDE_EFFORT_LEVELS` on effort-capable catalog models (still applying `effort_map`) and explicit `fastMode` boolean choices on catalog models lacking a static `fastMode` descriptor, while keeping `ultrathink` prompt injection restricted to models declaring `promptInjectedValues` (or unlisted Claude models) for v1 parity.
5. **Independent C-Gate review (Codex `anthropic/claude-opus-5-6`, `high`):** Returned `APPROVE` with 0 P0, 0 P1, 4 P2, 2 P3 on `daa02fb7d9`. Fixed P2 #1 (`[1m]` sibling context guard), P2 #3 (reverted non-adaptive `ultrathink` prompt injection), P2 #4 (drop `ultracode` when live effort levels exclude `xhigh`), and P3 #1 (comment) before opening the PR.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/claude-catalog-live-sync` | Claude catalog live-sync lane | `crates/goat2-engine-claude` + pinned cloud test + devlog | `daa02fb7d9` -> final commit on branch (2026-12-29) |

## Verification Proofs
- **Red-first proof (observed before fix on `fe74019ce3`):**
  - `cargo test --locked -p goat2-engine-claude --lib -- haiku_5_5_and_future_haiku_infer_1m_context_and_adaptive_effort live_initialize_reconciles_capabilities_onto_manifest_models manifest_models_set_adaptive_thinking_and_5_5_legacy_status_offline compiles_live_expanded_effort_fast_mode_and_native_opus_4_7_xhigh` -> FAILED (0 passed, 4 failed).
- **Post-fix & post-review proof (observed fresh after P2/P3 polish):**
  - `./scripts/disk-preflight.sh` -> ok (128 GB free, kache 2.4.0 healthy).
  - `CLAUDE_CONFIG_DIR=<empty-scratch-dir> cargo test --locked -p goat2-engine-claude` -> PASS (315 unit tests + all integration targets, 0 failed; isolated `CLAUDE_CONFIG_DIR` avoids ambient `~/.claude/settings.json` proxy keys triggering `closed_network::settings_override` against fake-CLI python fixtures).
  - `cargo test --locked -p goat2-host-cloud --lib drivers::claude` -> PASS (0 failed).
  - `cargo clippy --locked --all-targets -p goat2-engine-claude -- -D warnings` -> PASS (0 warnings).
  - `cargo clippy --locked --all-targets -p goat2-host-cloud -- -D warnings` -> PASS (0 warnings).
  - `cargo fmt --all -- --check` -> PASS.
  - `pnpm check:ratchets` -> PASS.
  - `python3 scripts/check-layers.py --manifests` -> PASS (80 crates, 0 without a layer, 0 layer violations).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (0 findings).
  - `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
  - File sizes (`.rs` cap 1,000 lines): `model_infer.rs` (857), `model_infer_tests.rs` (346), `models.rs` (879), `catalog.rs` (655), `probe/version.rs` (312), `crates/goat2-host-cloud/src/drivers/claude/tests.rs` (365). `crates/goat2-host-core/src` lines touched: `0`.
- **NOT RUN:** Whole-workspace `cargo test --workspace` (scoped to affected crates `goat2-engine-claude` and `goat2-host-cloud`; Stage 1 Fast CI / `ci:train` covers full workspace), live authenticated `claude` CLI session smoke test.

## Open Gaps
- **P2 follow-up (out of current write scope):** Plumbing per-instance reconciled live capabilities into `catalog::compile` (via `engine/factory.rs`, `launch.rs`, `engine.rs`) so runtime compilation also reflects live-removed `supportsEffort: false` or live-added `supportsThinkingOff: true` on manifest models.
- **P3 follow-up (out of current write scope):** Refresh `docs/design/devlog/2026-12-28-cloud-model-effort.md:48` note mentioning the former `opus-4-7` `xhigh -> max` remap.

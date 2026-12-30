# ACP Probe Context & Capability Metadata (Grok, Aside, ACP Registry, fx)

## Goal
Close the remaining live provider probe metadata drift in `crates/goat2-engine-acp` across Grok, Aside, ACP Registry, and fx so every discovered model accurately surfaces its live `context_window_tokens`, `supports_reasoning`, `supports_fast_mode`, and `ProviderOptionRole::Reasoning` descriptor metadata.

## Baseline & Audit Evidence
- Baseline commit: `52ab93e2ca1a681db721e3935e989062940937d4` (2026-12-29, `origin/goat2` post-Train #2 / `#7780`).
- Reported live probe evidence (2026-12-29):
  - Grok (`grok 2.0.31` `agent stdio` `initialize._meta.modelState.availableModels[]`): every model exposes `_meta.totalContextTokens` (e.g. `872_000` GPT-6.x, `1_000_000` Claude 5.x, `1_048_576` Gemini 4 / Kimi K3, `500_000` Grok 4.7), `_meta.supportsReasoningEffort`, and `reasoningEfforts[]`.
  - Aside (`aside 2.26`) & ACP Registry: models expose `_meta.contextWindowTokens` / `_meta.totalContextTokens`, reasoning options (`thought_level` / `reasoningEffort` / `_meta.supportsReasoning` / `_meta.supportsReasoningEffort`), and speed-tier options (`serviceTier` / `_meta.speeds` / `_meta.supportsFastMode`).
  - fx: exposes its `effort` select option without `ProviderOptionRole::Reasoning` and without setting `supports_reasoning`.
- Code audit findings at `52ab93e2ca1`:
  - `crates/goat2-engine-acp/src/probe_grok.rs:150-165` (`grok_model_capabilities`): ignored `_meta.totalContextTokens`/`_meta.contextWindowTokens`, left `supports_reasoning: None`, left `role: None` on the `reasoningEffort` descriptor, and returned `empty_capabilities()` early when `reasoningEfforts` was empty (dropping context/flag metadata).
  - `crates/goat2-engine-acp/src/probe_models.rs:449-475,550-635,683-702,780-810`: only read `_meta.contextWindowTokens` without `totalContextTokens` and without `1..=MAX_SAFE_WIRE_INTEGER` bounds; never populated `caps.supports_reasoning` or `caps.supports_fast_mode` in `models_from_discovery`, `apply_live_configuration`, or `with_learned_model_options`.
  - `crates/goat2-engine-acp/src/probe_fx.rs:37-71`: set `role: None` on `fx_effort_option_descriptor()` and left `supports_reasoning: None` in `fx_models()`.

## Decisions
- **Safe positive wire-integer bounds (`1..=goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER`):** Adopted across both `probe_grok.rs` and `probe_models.rs` (matching `goat2-engine-codex` and `antigravity_account_models.rs`) so `0`, negative, fractional, non-integer, and `> 9_007_199_254_740_991` values are rejected cleanly and cannot break wire serialization.
- **No struct-breaking fields on `ProbeModel`:** `probe_discovery.rs` (outside this lane's write scope) constructs `ProbeModel` by exhaustive literal. Per-model `_meta` capability hints (`ProbeModelCapabilityHints`) are stored in `LiveConfiguration::model_capability_hints` (with `Default`), preserving full compile compatibility across untouched sibling modules while carrying explicit `supportsReasoning`/`supportsReasoningEffort`/`supportsFastMode` hints through `normalize_live_configuration`, `models_from_discovery`, and `apply_live_configuration`.
- **Opt-out & live-discovery consistency:** Explicit `_meta.supportsReasoning: false` / `_meta.supportsReasoningEffort: false` and `_meta.supportsFastMode: false` opt-outs set the corresponding flag to `None` and strip matching reasoning/fast descriptors in `apply_capability_flags` so `providerManifest.ts` stays consistent. Standard-only `speeds: ["standard"]` never falsely advertises fast mode (`fast`, `ultrafast`, `priority` only). When `with_learned_model_options` later observes live reasoning/fast config options by selecting a model, those live observed options take precedence and upgrade `supports_reasoning` / `supports_fast_mode` to `Some(true)`.
- **File size discipline:** Every modified production `.rs` file is <= 1,000 lines (`probe_grok.rs`: 911L, `probe_models.rs`: 1,000L, `probe_fx.rs`: 457L).

## Independent Cross-Model Review
- **Opus 5.6 (`anthropic/claude-opus-5-6`, `high`, `runtimeMode: "full-access"`) R1 on `9c005dbe26`: APPROVE (0 P0, 0 P1).**
  - Addressed in-scope P2/P3 polish in the follow-up commit:
    - P2 (`with_learned_model_options` vs `_meta` opt-out): documented live learned-option precedence and added explicit regression test coverage.
    - P3 #2 (`supportsReasoning: false` / `supportsFastMode: false` descriptor parity): `apply_capability_flags` now strips opted-out reasoning/fast descriptors so flags and descriptors agree.
    - P3 #4 (test coverage): added assertions for `reg/secondary` inherited `supports_fast_mode`, `supportsReasoning: false` descriptor stripping, learned-option precedence over opt-out, and `apply_live_configuration`.
  - Deferred out-of-scope P3 note: moving `_meta` helpers into `probe_models_meta.rs` was kept out of this lane to stay strictly inside the assigned write scope.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/acp-probe-context-and-capabilities` | ACP probe capabilities lane | `probe_grok.rs`, `probe_models.rs`, `probe_fx.rs` (+ tests + devlog) | `9c005dbe26` + R1 P2/P3 polish commit (2026-12-29) |

## Verification Proofs
- **Red-first regression proof (observed before fix):**
  - `cargo test --locked -p goat2-engine-acp --lib -- live_grok_2_0_31 grok_context_window_tokens_rejects aside_2_26_and_acp_registry_surface probe_models_context_window_rejects effort_descriptor_sets_reasoning_role` -> **5 failed, 0 passed** (exit 1).
- **Green verification (observed after fix & R1 polish):**
  - Targeted 5 regression tests -> **5 passed, 0 failed** (exit 0).
  - `cargo test --locked -p goat2-engine-acp --lib -- probe::grok probe::models probe::fx probe::aside probe::registry` -> **31 passed, 0 failed** (exit 0).
  - `cargo test --locked -p goat2-engine-acp --lib` -> **815 passed, 1 failed** (the 1 failure is the pre-existing untouched `probe::antigravity::tests::resolution_prefers_custom_then_runtime_then_agy` picking up locally installed `agy` binary on Windows; `probe_antigravity*` is outside write scope).
  - `cargo test --locked -p goat2-engine-acp --test "*" --no-fail-fast` -> **359 passed, 0 failed** (exit 0).
  - `cargo clippy --locked --all-targets -p goat2-engine-acp -- -D warnings` -> **0 warnings** (exit 0).
  - `rustfmt --edition 2024 --check` on all 5 touched `.rs` files -> **exit 0**.
  - `NODE_OPTIONS=--experimental-strip-types pnpm check:ratchets` -> **exit 0** (all ratchets pass).
  - `py scripts/check-layers.py --manifests` -> **80 crates, 0 without a layer, 0 layer violations** (exit 0).
  - `node --experimental-strip-types scripts/check-discipline.ts origin/goat2 HEAD` -> **0 finding(s)** (exit 0).
  - `.dSYM` count in `target/debug/deps`: **0**.
  - Diff lines in `crates/goat2-host-core/src`: **0**.
- `NOT RUN:` `scripts/disk-preflight.sh` (POSIX/macOS kache check; verified free disk directly on Windows at ~337 GB free, well above the 40 GB floor).

## Base Refresh (2026-12-31)
- Merged `origin/goat2` at `4ce5e85045a` with forward merge commit `11d1490d2c`. No conflicts, and no file deleted on the base came back.
- The merge left the branch at +657 test lines and +10 comment lines against the base. The new cases are now tables in the existing `probe_models`, `probe_grok` and `probe_fx` tests, and `probe_aside_tests.rs` shares helpers for its fake bridges. Result: -30 test lines, 0 comment lines, 0 test files.
- Test names in the proofs above predate this change. The current ones are `aside_and_acp_registry_surface_context_reasoning_and_fast_mode`, `live_models_carry_context_window_and_reasoning`, `context_window_accepts_only_positive_safe_integers` (in both `probe_models` and `probe_grok`) and `default_model_carries_the_status_alias`. The two Grok exit-status tests are now `initialize_probe_reports_the_exit_status_of_a_child_that_exited`.
- Ten temporary production changes (token bounds, key fallback, opt-outs, reasoning roles, fast tiers, learned-option precedence) each made the matching tests fail.
- `cargo test --locked -p goat2-engine-acp --no-fail-fast` on macOS: 1,000 library and 398 integration tests passed, 0 failed, 2 ignored. Clippy with `--all-targets -- -D warnings` is clean.
- `NOT RUN:` Windows and Linux tests on the refreshed head.

## Open Gaps
- Stage 1 PR ready for `[GOAT2GOAT]` `ci:train` batch merge (do NOT direct-merge).
- Optional future cleanup: move `probe_models.rs` `_meta` capability helpers into `probe_models_meta.rs` in a follow-up refactor if `probe_models.rs` grows further.

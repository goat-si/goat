# OpenCode & Muse Live Probe Capabilities

## Goal
Preserve full model capability metadata reported by OpenCode (`opencode 1.19.6`, v1 `/provider` and v2 `/api/model`) and Muse (`muse 1.5.5`, `model/list`) probes (drift reported by coordinator on 2026-12-29): `contextWindowTokens`, `maxOutputTokens`, `supportsReasoning`, `inputModalities` (OpenCode), and `role: "reasoning"` on reasoning option descriptors, enforcing positive safe wire integer bounds (`1..=9_007_199_254_740_991`) and graceful handling of missing or invalid fields.

## Baseline & Audit Evidence
- Baseline commit: `fe74019ce3b39a95588a15278011a2475d2458b3` (`origin/goat2`, 2026-12-29).
- Reported (coordinator brief, 2026-12-29): live `opencode 1.19.6` (251 models) and `muse 1.5.5` (6 models) probes dropped `contextWindowTokens`, `maxOutputTokens`, `supportsReasoning`, `inputModalities`, and `role: Reasoning`.
- Observed in code:
  - `crates/goat2-engine-opencode/src/v1/probe.rs:17-62` (`variant_capabilities`) emits `"optionDescriptors"` without `"role": "reasoning"`; `inventory_models` (`v1/probe.rs:342-380`) ignores `limit.context`, `limit.output`, `capabilities.reasoning`, and `capabilities.input`, and sets `capabilities: None` whenever `variants` is empty.
  - `crates/goat2-engine-opencode/src/v2/probe/inventory.rs:15-106,192-233` (`CatalogModel`, `model`, `project_models`) drops `limit` and `capabilities` during catalog parsing and only calls `crate::v1::variant_capabilities`.
  - `crates/goat2-engine-sdk/src/muse/probe.rs:299-414` (`models`) ignores `contextLimit` and `outputLimit`, leaves `supports_reasoning: None`, and hardcodes `role: None` on the `reasoningEffort` select descriptor.
  - `crates/goat2-contracts/src/probe.rs:345-395` defines `ModelCapabilities` with `safe_u64_opt` (`<= MAX_SAFE_WIRE_INTEGER = 9_007_199_254_740_991`) on `context_window_tokens` and `max_output_tokens`, so oversized values would fail wire serialization/deserialization if not filtered before constructing `ModelCapabilities`.
  - Sibling probes (`crates/goat2-engine-sdk/src/pi/probe.rs:794,838-888`, `crates/goat2-engine-codex/src/probe/models.rs:550-646`) populate `Some(true)` entries in `ModelInputModalities` (returning `None` when empty) and set `role: Some(ProviderOptionRole::Reasoning)`.

## Decisions
- Enforce positive safe integer bounds (`1..=goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER`, accepting exact integral JSON floats as in `v1/turn_usage.rs`) on `limit.context`, `limit.output`, `contextLimit`, and `outputLimit`; reject zero, negative, fractional, non-numeric, and `> MAX_SAFE_WIRE_INTEGER` values to `None` without dropping the model or invalidating OpenCode v2's catalog.
- Keep `crate::v1::variant_capabilities` signature unchanged and keep helper functions file-local (avoiding edits outside the strict write scope in `v1/mod.rs` or `common/`), adding `role: Some(ProviderOptionRole::Reasoning)` and `supports_reasoning: Some(true)` when variants are present.
- In OpenCode v1/v2, map explicit `capabilities.reasoning` booleans (`Some(true)` / `Some(false)`) directly to `supports_reasoning` (defensive in v2 where servers typically omit `capabilities.reasoning` and derive reasoning from `variants`), falling back to `Some(true)` when `capabilities.reasoning` is omitted and reasoning variants exist. Map `capabilities.input` (`image`/`audio`/`video`/`pdf`, supporting both v1 boolean-map objects and v2 string arrays) to `Some(ModelInputModalities)` when at least one modality is `true`, else `None`.
- In Muse, derive `supports_reasoning` from explicit `supportsReasoning` if present, else `Some(true)` when `efforts` contains any non-`"none"` tier, `Some(false)` when `variants` is explicitly empty or only `"none"`, and `None` otherwise; set `role: Some(ProviderOptionRole::Reasoning)` on `reasoningEffort`.
- Replacement check: no symbols/helpers were deleted or shadowed; `crate::v1::variant_capabilities` remains the single variant descriptor builder for both v1 and v2.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/opencode-muse-live-capabilities` | OpenCode & Muse live capabilities lane | `goat2-engine-opencode` v1/v2 probes + `goat2-engine-sdk` Muse probe | Updated at final commit (2026-12-29) |

## Verification Proofs
- Red-first regression proof before fix (on `fe74019ce3b39a95588a15278011a2475d2458b3` + test additions):
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-engine-opencode --lib probe` -> 4 failed (`inventory_parses_live_opencode_1_19_6_capabilities_and_edge_cases`, `variant_default_rules_follow_provider`, `catalog_preserves_live_capabilities_and_ignores_invalid_optional_bounds`, `projection_sorts_by_name_labels_providers_and_marks_legacy`).
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-engine-sdk --lib muse::probe` -> new/updated Muse assertions failed (`catalog_matches_helper_rules`, `live_muse_1_5_5_catalog_capabilities_and_bounds`).
- Post-fix verification (observed locally):
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-engine-opencode -p goat2-engine-sdk` -> PASS (0 failures across all unit and integration tests).
  - `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -p goat2-engine-opencode -p goat2-engine-sdk -- -D warnings` -> PASS (0 warnings).
  - `cargo fmt --all -- --check` -> PASS.
  - `python3 scripts/check-layers.py --manifests` -> PASS (`80 crates, 0 without a layer, 0 layer violations`).
  - `pnpm check:ratchets` -> PASS (all ratchets green).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (`discipline: 0 finding(s)`).
  - Line counts: `crates/goat2-engine-opencode/src/v1/probe.rs` = 462 lines, `crates/goat2-engine-opencode/src/v2/probe/inventory.rs` = 301 lines, `crates/goat2-engine-sdk/src/muse/probe.rs` = 651 lines (all <= 1,000 lines; `crates/goat2-host-core/src` = 0 lines; 0 new `ClientFrame`/`HostFrame` variants; `0 .dSYM` bundles).
  - Cross-model pre-PR review (Codex `anthropic/claude-opus-5-6`, `high`, Round 1 on `a61a2166`): **0 P0/P1 findings, Approved for PR**; addressed P2-2 (v2 `capabilities.input` string-array fixture coverage in `inventory_tests.rs`) and P3-3 (devlog completion) in follow-up commit.
- NOT RUN: full workspace `cargo test --workspace` (scoped to changed crates `goat2-engine-opencode` and `goat2-engine-sdk`), live `opencode`/`muse` binary execution on this host (binaries not installed on this sandbox).

## Open Gaps
- P2 (fix-forward, out of write scope): iOS (`LiveGoatCoreClientFrames+Catalog.swift`) and Android (`ModelSwitchOptionsSanitizer.kt`) treat `supportsReasoning: true` without an option descriptor as offering default effort choices that OpenCode ignores (shared with `pi/probe.rs:873`); track in a separate mobile client lane.
- P3 (fix-forward, out of write scope): deduplicate `positive_safe_token_count` / `input_modalities` into `crates/goat2-engine-opencode/src/common/` when touching shared crate files.
- Stage 1 PR ready for coordinator batch/train (`ci:train`); do not direct-merge.

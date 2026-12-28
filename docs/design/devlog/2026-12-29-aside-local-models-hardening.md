# Aside Local Model Discovery Hardening

## Goal
Harden local Aside Desktop model discovery in `crates/goat2-aside-acp/src/local_models.rs` (stacked on `feat/aside-local-models-completeness`, commit `150d65b99d`) by fixing four real-world edge-case P2 findings from PR #7692 review while preserving strict symlink confinement (`O_NOFOLLOW`), the `<= 1 MiB` post-stat read cap, zero secret retention (`IgnoredAny`), the `<= 1,000`-line file cap on `local_models.rs`, and zero edits to `crates/goat2-host-core/src`.

Specifically:
1. **Unknown reasoning capability on string-form models**: Distinguish `reasoning: None` (unknown capability, defaulting to standard `["low", "medium", "high", "ultrabrowse"]` efforts) from explicit `reasoning: Some(false)` (`["off"]`) so string-form `customModels` and `asideModelCatalog.added` entries do not clamp requested `high` effort down to `--effort off`.
2. **Built-in Aside ID preservation**: Prevent `asideModelCatalog.added` (and `customModels`) from emitting bare stubs for `aside/normal` or `aside/instant` ahead of `AsideCatalog::fallback`'s plan-aware built-in entries (which carry 200k context, full effort lists, and plan-aware Fast mode).
3. **Single provider-prefix stripping**: Stop calling `catalog::wire_model_id` after `strip_provider_prefix` or provider splitting so double-prefixed IDs such as `openrouter/openrouter/auto` and `aside/aside/nested-tier` strip at most once (and never strip again after `split_once('/')`), across `models.json`, `customModels`, `asideModelCatalog.added`, and `defaultModel`.
4. **Resilient per-field / per-item streaming parsing**: Replace strict `#[derive(Deserialize)]` structs and strict `map.next_value()?` field reads with streaming lossy Serde visitors (`LossyString`, `LossyProvider`, `LossyBool`, `LossyF64`, `LossyU32`, `NonNullValue`, `LossyThinkingMap`, `LossyVec`, `LossyMap`) that drain unexpected JSON shapes via `IgnoredAny` (never `serde_json::Value`), so mistyped optional fields (`customModels: {}`, `{"id": 42}`, `"contextWindow": "200k"`, non-string provider `name`, non-boolean `supportsFastMode`, mistyped `removed` elements) never discard `settings.json` or `models.json` or resurrect hidden models.

## Baseline & Audit Evidence
- Stacked base commit: `150d65b99dffd4db95f95807ddeff0009ed4fbae` (`origin/feat/aside-local-models-completeness`, PR #7692, 2026-12-28).
- Observed baseline tests on `150d65b99d`:
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-aside-acp --test local_models` -> `17 passed; 0 failed; 0 ignored`.
- Observed from reading code at `150d65b99d`:
  - `crates/goat2-aside-acp/src/local_models.rs:416-438, 480-493, 579-581`: string-form entries passed `reasoning: None` into `efforts()`, where `!reasoning.unwrap_or(levels.is_some() || available.is_some())` collapsed unknown capability to `["off"]`.
  - `crates/goat2-aside-acp/src/local_models.rs:281-288`: `asideModelCatalog.added` emitted `aside/normal` / `aside/instant` stubs that claimed `seen_models` before `AsideCatalog::fallback` built the plan-aware built-ins (`crates/goat2-aside-acp/src/catalog.rs:217-255`).
  - `crates/goat2-aside-acp/src/local_models.rs:531, 535, 638-642, 649`: `model_entry` and `preferred_model` called `strip_provider_prefix` or `split_provider_model` and then called `wire_model_id`, stripping `<provider>/` a second time (`openrouter/openrouter/auto` -> `openrouter/auto`).
  - `crates/goat2-aside-acp/src/local_models.rs:57, 70-73, 81, 153-167`: derived deserializers and strict `map.next_value()?` aborted the entire `settings.json` or `models.json` on any mistyped optional field.
- Phase A (Pre-Build Design Audit, read-only subagent): identified four refinements incorporated before coding — a 3-state `LossyProvider` (`Missing | Valid(String) | Invalid`) to prevent mistyped numeric/object `provider` fields from misattributing `modelId` prefixes; complete `serde_json` `deserialize_any` visitor coverage (`visit_u64`/`visit_i64`/`visit_f64`/`visit_unit`); applying the built-in Aside ID skip consistently across both `asideModelCatalog.added` and `customModels`; and using untrimmed `split_once('/')` (`split_untrimmed_provider_model`) so whitespace around `/` is rejected uniformly.
- Observed red-first proof (after adding 4 regression tests to `crates/goat2-aside-acp/tests/local_models.rs` before editing `local_models.rs`):
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-aside-acp --test local_models` -> `17 passed; 4 failed` (`string_form_models_preserve_standard_efforts_while_explicit_non_reasoning_stays_off`, `aside_catalog_added_builtin_ids_do_not_clobber_builtin_metadata`, `double_provider_prefix_is_stripped_at_most_once_and_never_after_split`, `mistyped_optional_fields_do_not_discard_settings_or_models_and_never_retain_secrets`).

## Decisions
- **Streaming `IgnoredAny` lossy visitors instead of `serde_json::Value`**: All unexpected JSON types and unknown keys are drained directly via `serde::de::IgnoredAny`, guaranteeing secrets (`apiKey`, `headers`, `token`, `email`, `baseUrl`, `thinkingLevelMap` values) are never buffered in memory and parse errors are still silently dropped.
- **3-state `LossyProvider`**: Distinguishes omitted/`null`/blank provider (`Missing`) from mistyped non-string values (`Invalid`), rejecting only the malformed item or `defaultModel` while keeping sibling items and `asideModelCatalog.removed` intact.
- **Skip built-in Aside IDs in settings lists**: `is_builtin_aside_model` skips `aside/normal` and `aside/instant` in `asideModelCatalog.added` and `customModels` so `AsideCatalog::fallback` supplies the authoritative plan-aware built-ins while honoring `asideModelCatalog.removed` and `defaultModel`.
- **Single-strip wire ID construction**: `model_entry` takes `strip_prefix: bool` (`true` for `models.json`, explicit-provider objects, and `asideModelCatalog.added`; `false` when `split_untrimmed_provider_model` already split the prefix), formatting `format!("{provider}/{raw_model}")` after strict `is_valid_provider_slug` and `is_valid_model_segment` checks.
- **Pre-PR independent C-Gate review (read-only subagent)**: Returned `APPROVE` with 0 P0 / 0 P1 / 0 P2 findings and 3 minor P3 suggestions (removing redundant `visit_string` methods to recover line headroom, aligning `LossyThinkingMap` key matching with `trim().eq_ignore_ascii_case`, and adding edge-case coverage for `thinkingLevelMap` / object double-prefix permutations). All 3 P3 improvements were applied and re-verified fresh.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/aside-local-models-hardening` | Track A Wave 2 Polish | `crates/goat2-aside-acp/src/local_models.rs`, `crates/goat2-aside-acp/tests/local_models.rs`, this devlog | stacked on `150d65b99d` (2026-12-28) |

## Verification Proofs
All commands run fresh after final edits (Linux x86_64):
- `wc -l crates/goat2-aside-acp/src/local_models.rs` -> `980` (`<= 1,000`).
- `cargo fmt --all -- --check` -> exit `0`.
- `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-aside-acp` -> exit `0` (`90 passed; 0 failed; 0 ignored`: 35 lib unit tests, 5 `acp_integration`, 1 `cli_lifecycle`, 5 `cli_media`, 6 `commands`, 22 `local_models`, 8 `remote_media`, 8 `usage_and_access`).
- `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -p goat2-aside-acp -- -D warnings` -> exit `0` (0 warnings).
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
- `git diff -- crates/goat2-host-core/src | wc -l` -> `0` (untouched).
- `node scripts/check-discipline.ts origin/feat/aside-local-models-completeness HEAD` -> run after commit (recorded in handoff report).
- `NOT RUN:` full workspace `cargo test --workspace` (scoped to `goat2-aside-acp` per lane brief and memory budget), macOS/Windows native `cargo test -p goat2-aside-acp` (Linux x86_64 VM only).

## Open Gaps
- Coordinator branch push / PR creation (if direct `git push` returns HTTP 403, delivered via verified `git bundle` on `origin/feat/aside-local-models-completeness..HEAD`).

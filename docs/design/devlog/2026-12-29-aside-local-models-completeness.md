# Aside Local Model Discovery Completeness

## Goal
Close all remaining non-secret local model discovery gaps in `crates/goat2-aside-acp/src/local_models.rs` while keeping the change strictly disjoint from `catalog.rs`, `server.rs`, `turn.rs`, `remote_stream.rs`, and `cli.rs`, and strictly maintaining symlink confinement, the 1 MiB file cap, and zero secret retention.

Specifically:
- Parse `ProviderMetadata.name` for custom human-readable provider display labels (with sanitization and fallback to `human_provider_label`).
- Parse `ModelMetadata.supportsFastMode` and `ModelMetadata.supportsUltrafastMode` so local ACP sessions expose real `Standard` / `Fast` / `Ultrafast` speed capabilities and clamping.
- Parse `SettingsFile.customModels` (string and object entries) and `asideModelCatalog.added` (user-added Aside managed models alongside existing `removed` filtering).
- Preserve nested-slash model IDs cleanly (`opencodex/anthropic/claude-opus-5-6` keeps `provider = "opencodex"` without truncating or double-prefixing, while rejecting empty/invalid slash segments).
- Enforce symlink confinement (`O_NOFOLLOW` step-by-step via `open_below`), `<= 1 MiB` read enforcement (including post-stat read cap), and zero secret retention across `models.json`, `settings.json`, and `accounts.json`.

## Baseline & Audit Evidence
- Baseline commit: `5fdcd83582` (`origin/goat2`, 2026-12-28).
- Observed from reading code at `5fdcd83582`:
  - `crates/goat2-aside-acp/src/local_models.rs:47-61`: `ProviderMetadata` omitted `name`; `ModelMetadata` omitted `supportsFastMode`, `supportsUltrafastMode`, and `availableThinkingLevels`; `model_entry` hardcoded `speeds: vec![SPEED_STANDARD.to_owned()]` and `source_label: human_provider_label(provider, None)`.
  - `crates/goat2-aside-acp/src/local_models.rs:64-85`: `SettingsFile` omitted `customModels`; `ManagedCatalog` parsed only `removed` and omitted `added`.
  - `crates/goat2-aside-acp/src/local_models.rs:146-157`: `read_metadata` checked `meta.len() <= MAX_FILE_BYTES` before reading with `take(MAX_FILE_BYTES)` instead of rejecting post-stat growth past `MAX_FILE_BYTES`.
  - `crates/goat2-aside-acp/src/local_models.rs:256-262`: `preferred_model` required `default.provider` even when `modelId` carried a `provider/model` prefix, and copied unvalidated `thinkingLevel` / `speed` strings verbatim into `PreferredModel`.
  - `crates/goat2-aside-acp/src/catalog.rs:175-215`: `AsideCatalog::fallback` already honors `model.source_label`, `model.speeds`, `local.removed`, and `models.toml` precedence without requiring edits to `catalog.rs`.
- Observed baseline tests (`5fdcd83582`): `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-aside-acp --test local_models` -> `12 passed; 0 failed; 0 ignored`.
- Observed red-first proof (after adding 5 new tests to `crates/goat2-aside-acp/tests/local_models.rs` before editing `local_models.rs`): `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-aside-acp --test local_models` -> `12 passed; 5 failed` (each new test failed on its targeted gap, including the canary test exposing unvalidated `defaultModel.thinkingLevel`/`speed` retention).

## Decisions
- **Streaming allowlist deserialization for `settings.json` model items** (implemented in `local_models.rs`): `SettingsModelItem` uses a custom `serde::de::Visitor` that accepts string IDs, reads only explicitly allowlisted non-secret keys on objects while skipping all other keys (`apiKey`, `headers`, `baseUrl`, `token`, `email`, etc.) via `IgnoredAny` with zero buffering, and turns unexpected item types (`null`, numbers, arrays) into `SettingsModelItem::Ignored` so one malformed item cannot break the rest of `settings.json`.
- **Nullable collections & strict validation**: `ProviderMetadata.models` and `ManagedCatalog.removed` accept `null` cleanly; `defaultModel.thinkingLevel` and `defaultModel.speed` are normalized against known effort/speed allowlists so arbitrary strings or canaries are never stored in `PreferredModel`.
- **Precedence & deduplication**: `models.toml` (handled in `catalog.rs`) > `models.json` providers > `settings.json` `customModels` (inheriting `ProviderMetadata.name` for matching provider slugs unless overridden) > `settings.json` `asideModelCatalog.added` > built-in Aside models (`catalog.rs`). `asideModelCatalog.removed` filters `aside/` models both inside `load_local_models` and in `catalog.rs`.
- **Nested-slash hygiene**: Provider slugs reject `/`, leading `-`, whitespace padding, and control characters; model segments validate `is_plain_text` and non-empty `/`-delimited segments so `opencodex/anthropic/claude-opus-5-6` and `openrouter/org/family/model-v2` pass while `opencodex//empty`, `/leading`, and `trailing/` are rejected.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/aside-local-models-completeness` | Track A Wave 2 Lane C-1 | `crates/goat2-aside-acp/src/local_models.rs`, `crates/goat2-aside-acp/tests/local_models.rs`, this devlog | branched from `5fdcd83582` (2026-12-28) |

## Verification Proofs
All commands run fresh on the implemented changes (Linux x86_64):
- `cargo fmt --all -- --check` -> exit `0`.
- `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-aside-acp` -> exit `0` (`85 passed; 0 failed; 0 ignored`: 35 lib unit tests, 5 `acp_integration`, 1 `cli_lifecycle`, 5 `cli_media`, 6 `commands`, 17 `local_models`, 8 `remote_media`, 8 `usage_and_access`).
- `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -p goat2-aside-acp -- -D warnings` -> exit `0` (0 warnings).
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> run after commit (recorded in handoff report).
- `NOT RUN:` full workspace `cargo test --workspace` (scoped to `goat2-aside-acp` per lane brief and memory budget), macOS/Windows native `cargo test -p goat2-aside-acp` (Linux VM only), remote `git push` (delivered via verified git bundle per coordinator fallback rule).

## Open Gaps
- Coordinator push, cross-model review, and PR creation from the attached git bundle.

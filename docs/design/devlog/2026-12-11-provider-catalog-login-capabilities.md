# 2026-12-11 — Login-Aware Provider Model Catalog, Capability Manifest & P0 Fixes

- **Base SHA:** `613edc4b4b0` (merged latest `origin/goat2` at `a167c2cf84d`)
- **Implementation Commit:** `524b4e01fae`
- **Work Class:** C3 (shared wire contracts, host provider lifecycle, MCP projection, Web & Mobile UI)
- **Status:** Phase C / D (ready for PR)

## 4-Layer Vertical Wiring Table

| Layer | Scope | Modules |
|---|---|---|
| **1. Contracts** | Additive 5-state `ProviderLoginState` (`signed_in`, `api_key`, `logged_out`, `not_installed`, `error`), `ProviderAuthSource`, `CatalogFreshness`, `ModelInputModalities`, `ModelOutputModalities`, expanded `ModelCapabilities`, and unified `ProviderCapabilityManifest` — preserving frozen v1 schemas (`rc3_forward_compat`, `frozen_v1`) and `packages/v1/` compatibility. | `crates/goat2-contracts/src/{probe.rs,capabilities.rs,provider.rs}`, `crates/goat2-contracts/tests/provider_catalog_capabilities.rs`, regenerated `packages/contracts-rs/` |
| **2. Engines & Host** | (a) Retained catalog models across `not_installed_row()` and unauthenticated/offline/disabled slots; added disk-persisted `ProviderCatalogCache` (`<dataDir>/provider-catalog-cache.json`, serialized atomic `0600` writes with monotonic temp suffixes and 8 MiB read bound, 30s provisional / 15m steady TTL, binary+account fingerprint) hydrating only when `!holds_no_result`. (b) Extracted MCP `provider.list` row builder to `crates/goat2-host-engines/src/providers/mcp_list.rs` (keeping `crates/goat2-host-core/src/` net lines negative) exposing `loginState`, `auth`, `catalogFreshness`, `capabilityManifest`, and full model capabilities with full `redact_log` coverage. (c) Added `binary_identity.rs` (canonical path + concurrent bounded `--version` fingerprinting) so `agent`/`cursor-agent` probes reject unrelated binaries. (d) Removed `driver == "codex"` Plan-mode hardcode in `launch.rs`, wired fail-closed Claude `PermissionMode::for_modes` (overriding `FullAccess` and `--dangerously-skip-permissions`), wired ACP Plan-mode enforcement with fail-closed `restore_after_plan`, deferred policy mutation, and per-instance `plan_mode_supported`. (e) Populated expanded `ModelCapabilities` across Codex, Claude, Antigravity, Pi (`role: Some(Reasoning)` on `"thinking"`), restored `opencode2`/`muse` capability metadata, mapped Cursor `planRequired`/`expired`/`source`, projected ACP `usage_update.used` + `cost`, and decoupled ACP v2 `subagent_update` extraction from `follows_agent_work_state()`. | `crates/goat2-host-engines/src/providers/{catalog_cache,capability_manifest,binary_identity,mcp_list,mod,refresh,entries,launch,install_recipes}.rs`, `crates/goat2-host-engines/src/engine/acp/registry_engine.rs`, `crates/goat2-host-core/src/core/mcp_ops/providers_worktrees.rs`, `crates/goat2-engine-{codex,claude,acp,sdk}/`, `apps/engine-helper/src/engines/{cursor,opencode2,muse}/` |
| **3. Client & UI** | Preserved all new contract fields in `@goat2/client` (`providerSanitize.ts`, `providerManifest.ts`); fixed generated-image tool matching (`generateimage`, `image-generator`) in Web `workGroupRows.ts` (`scripts/v1-lift.d/timeline.txt` updated) & Mobile `threadActivity.ts`; wired Pi `"thinking"`/`"thinkingLevel"` and symmetric extra select/boolean options in Web `modelTraits.ts` / `ModelChip.tsx` and Mobile `MobileNewBotModel.tsx`; added neutral monochrome 5-state login badges, `Cached` cue, and compact capability pills (`1M`, `Img`, `PDF`, `Vid`) in Web `ModelCatalogBadges.tsx` + `ModelChip.tsx` (< 1000 lines); updated all 9 Web locales. | `packages/goat2-client/src/{providerSanitize,providerManifest,exports/settings}.ts`, `apps/web/src/providers/{sanitize,view,modelTraits,ModelCatalogBadges,ModelChip}.tsx`, `apps/web/src/v1/seam/goat2/timeline/messages-timeline/workGroupRows.ts`, `apps/web/src/i18n/translations/*/providers.json`, `apps/mobile/src/{lib/threadActivity.ts,features/goat-bot/MobileNewBotModel.tsx}` |
| **4. Proof & Gates** | RED-first Rust + TS tests; A-Gate & 2-round independent C-Gate diff reviews (`antigravity/gemini-4-neon` at `high`); exact-HEAD fmt/check/clippy/test/typecheck/ratchets/i18n/v1-lift/discipline checks; Web Light & Dark Playwright screenshots and Mobile iOS Simulator (Hermes, paired isolated GOAT Dev host via Phone Use) screenshots. | Unit/integration suites + PR evidence |

## Review & Audit Summary

- **A-Gate Plan Audit:** Validated additive-only contract design, ratchet protection (`host-core-src-lines`, `prompt-budget`, `ModelChip.tsx` < 1000 lines), and non-overlap boundaries.
- **C-Gate Diff Review (Round 1 -> Round 2 PASS):**
  - P0/P1 findings fixed and verified in Round 2:
    1. Added `goat2_secret_redaction::redact_log` over `mcp_list.rs` free-text fields before truncation.
    2. Overrode `folds.permission_mode` in Claude `build_launch` so `--dangerously-skip-permissions` in `launchArgs` cannot widen Plan mode.
    3. Made ACP `restore_after_plan` fail closed and deferred `policy.runtime_mode` mutation until the mode write succeeds.
    4. Serialized `ProviderCatalogCache` disk writes behind `tokio::sync::Mutex<()>`, re-snapshotted under the lock, used monotonic `AtomicU64` temp suffixes with unlink-on-error, and bounded disk reads at 8 MiB.
    5. Replaced sequential stdout/stderr reads in `binary_identity.rs` with concurrent bounded pipe readers to prevent pipe deadlock.
  - Additional refinements: decoupled ACP v2 `subagent_update` extraction from `follows_agent_work_state()` via `negotiated_v2`, gated `RegistryAgentEngine` `plan_mode_supported` per probed instance, and derived `login_state` after `auth.action` attachment in `entries.rs`.

## Base Merge Hygiene Notes (`origin/goat2 @ a167c2cf84d`)

- `origin/goat2` contained two pre-existing base issues that broke workspace builds/tests on merge:
  1. Duplicate `zeroize` key under `[workspace.dependencies]` in root `Cargo.toml` (`zeroize = "1"` and `zeroize = "1.9"`), which caused `cargo metadata` and `scripts/check-layers.py` (`pnpm check:ratchets`) to fail TOML parsing; deduplicated to `zeroize = "1.9"` (matching `Cargo.lock` `1.9.2`).
  2. Stale 513-char `relativePath` values in `crates/goat2-contracts/tests/fixtures/invalid/client_frame/{workspace_read_file_long_path,workspace_write_file_long_path}.json` after `#5115` raised `WORKSPACE_FILE_PATH_MAX_UTF16` from 512 to 4096; bumped both invalid fixtures to 4097 chars so `goat2-contracts --test roundtrip` passes.

## Verification Log

- **Contracts:** `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated --test provider_catalog_capabilities --test rc3_forward_compat --test frozen_v1` and `--test roundtrip -- invalid_inputs_are_rejected` — PASS.
- **Rust Engines & Host:**
  - `cargo test -p goat2-engine-claude --lib` (108/108) & `TMPDIR=/tmp cargo test -p goat2-engine-claude --test project_mcp_trust` (15/15) — PASS.
  - `cargo test -p goat2-engine-codex` — PASS.
  - `cargo test -p goat2-engine-sdk` (116/116 lib + integration) — PASS.
  - `TMPDIR=/tmp cargo test -p goat2-engine-acp --lib -- registry::modes engine::protocol_v2_tests agents::antigravity_account probe_models probe_registry` (58/58) — PASS.
  - `cargo test -p goat2-host-engines` (152/152 lib + integration) — PASS.
  - `TMPDIR=/tmp cargo test -p goat2-host --test mcp_provider` (3/3, including `provider_list_exposes_login_state_capabilities_and_disk_cached_catalog`) — PASS.
  - `TMPDIR=/tmp cargo test -p goat2-host-core --lib -- providers::host_tests core::actor::fork_guard core::actor::switch_blocker` (63/63) — PASS.
  - `cargo clippy -p goat2-contracts -p goat2-engine-codex -p goat2-engine-claude -p goat2-engine-acp -p goat2-engine-sdk -p goat2-host-engines -p goat2-host-core --all-targets -- -D warnings` — PASS (0 warnings).
  - `cargo fmt --check` & `cargo check --workspace --all-targets --locked` — PASS.
- **TypeScript / Web / Mobile / Engine Helper:**
  - `pnpm -r typecheck` — PASS (all workspace packages).
  - `apps/engine-helper`: 651/651 PASS.
  - `@goat2/client` (`providerManifest.test.ts`, `providerSanitize.test.ts`): PASS.
  - `apps/web` (`modelTraits`, `ModelCatalogBadges`, `ModelChip`, `sanitize.url`, `view`, `workGroupRows.generatedImage`): 55/55 PASS.
  - `apps/mobile` (`threadActivity.viewedImages`, `MobileNewBotModel`): 10/10 PASS.
- **Gates:**
  - `pnpm check:ratchets` — PASS (`host-core-src-lines` 151,804 / 152,090, `prompt-budget` 15,206 / 15,206, all zero-cap ratchets 0/0).
  - `pnpm check:i18n` — PASS (9 languages, 9,039 keys, 0 missing, 0 problems).
  - `python3 scripts/v1-lift.py --check` — PASS (0 problems).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` — verified on final commit.
- **Visual Proofs:**
  - Web Light & Dark mode ModelPicker screenshots (live signed-in + capability pills; logged-out + `Cached` + inline sign-in CTA + cached model rows).
  - Mobile iOS Simulator (`GOAT Dev iPhone`, Hermes Release build paired to isolated scratch GOAT Dev host via `scripts/mobile-paired-e2e.ts`, driven via GOAT Phone Use `screen.phone()`): expanded thread activity (`threadActivity.ts`) and live model/reasoning sheet, 0 JS errors; simulator shut down afterwards.
- **NOT RUN:**
  - `goat2-engine-acp` full `--lib` run (`agents::grok_sign_in::tests::timeout_kills_grandchild_process_group` hung >32m on unrelated process-group teardown; all 58 targeted ACP tests covering our changes ran and passed).
  - Full `cargo test --workspace` and cross-platform Windows/Linux CI (delegated to PR CI / coordinator cross-platform full CI).

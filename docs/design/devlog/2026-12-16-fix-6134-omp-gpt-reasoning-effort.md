# Oh My Pi reasoning choices for GPT models

## Goal

For #6134, switching between Claude and GPT in the Oh My Pi composer should show each model’s advertised thinking choices. Changing the level should apply it to the active ACP session.

## Baseline and audit

Reported on Windows in #6134. The issue compares GOAT catalogs, with no raw ACP trace. Inspected GOAT 2 at `6dd28c99779c777e038fead0cda9426963de8ef5` on 2026-12-16.

- The preset creates a local `omp` instance (`apps/web/src/providers/ProvidersMode.ux.test.tsx:396-422`). The resolved local executable identifies the agent, independent of the display name or instance ID.
- Inspected upstream Oh My Pi at `b9a42ecc92b3e6c02490e3eba175cb0b4670337e`. In `packages/coding-agent/src/modes/acp/acp-agent.ts:1239-1277,2668-2726`, changing the model returns a new `configOptions` array. The `thinking` select has category `thought_level` and uses the active session’s available levels.
- `crates/goat2-host-engines/src/engine/acp/registry.rs:118` left automatic discovery off. In `crates/goat2-engine-acp/src/probe_models.rs:475-489,510-590,704-739`, shared options like mode reach every model. Thinking stays with the current model unless the agent supplies per-model metadata or discovery learns it. The baseline opt-in test in `tests/probe_status.rs:652` passed because it explicitly enabled discovery.
- Provider code lives in `crates/goat2-host-engines/src/providers/`. The disk cache clones the live model list (`catalog_cache.rs:87-108`), and `entries.rs:158-165,398-409` fills an empty list from compatible cached data. Neither stage can supply missing descriptors. `mcp_list.rs:396-424` projects the model’s choices for `provider.list`.
- `packages/contracts/src/model.ts:108-112` already carries option descriptors. `apps/web/src/providers/ModelChip.tsx:341-344,377-380` resolves the current selection on render. `modelTraits.ts:11-45` accepts both the thinking ID and the reasoning role. A missing descriptor explains the missing control.
- `crates/goat2-engine-acp/src/registry/mod.rs:179-192` and `src/flavor.rs:1457-1505` also omitted the selected thinking value from registry model writes.

## Decisions

Use OMP’s own descriptors and IDs. GOAT 1 at `916b5ccc1b2` reads models in batches and restores the original (`packages/provider-acp-registry/src/server/modelDiscovery.ts:33-91`), merges learned options by model (`learnedModelOptions.ts:205-246`) and checks option writes against live choices (`packages/provider-acp/src/server/adapter.ts:6076-6113`).

The plan audit found that a hard first batch or a fixed number of follow-ups can repeatedly miss later models. Keep discovery bounded by time per probe and by eligible model count across a sweep. Keep transient state separate for each provider binding. Preserve the behavior of other agents and the existing composer.

## Implementation and Review

- Enabled automatic per-model option discovery for local Oh My Pi (`AgentKind::Omp`) in `crates/goat2-host-engines/src/engine/acp/registry.rs`, scoped per instance binding (`ModelDiscovery`) in `crates/goat2-host-engines/src/engine/acp/registry_engine.rs` and `crates/goat2-engine-acp/src/probe_discovery.rs`.
- Applied selected `thinking` options on OMP model writes via `ModelWrite::Sequence` in `crates/goat2-engine-acp/src/registry/mod.rs` (validated against the live choices returned after switching models).
- **Review Round 1** (local `codex / gpt-6.1-terra`, read-only): requested changes for:
  - **P1:** `registry_engine.rs` waited on the per-instance probe lock inside the host's 44s `PROBE_DEADLINE`, while `probe_registry.rs` calculated a fresh discovery deadline after lock acquisition and `AbortOnDrop` aborted mid-switch without restoring OMP's original model.
  - **P2:** `probe_discovery.rs` only marked `progressed` on confirmed selections (`Ok(Some(_))`) and cleared `progressed` on timeout, so a wholly refused batch of 24 models or a timeout could stop discovery before reaching later GPT models.
- **Fixes for Round 1:**
  - Propagated `host_deadline` (captured at entry to `probe_instance_with` / `probe_instance`, prior to index reload, resolution, and `turn.lock_owned().await`) into `ProbeConfig::discovery_deadline`, bounding discovery with `RESTORE_TIMEOUT + PROBE_SESSION_DELETE_TIMEOUT + CLOSE_MARGIN` reserve.
  - Added cancellation-protected restoration (`RestoreGuard` in `crates/goat2-engine-acp/src/probe_discovery.rs` + `ProbeCancelGuard` in `crates/goat2-host-engines/src/engine/acp/registry_engine.rs`) so dropping/aborting a probe mid-discovery restores the original model (`resend_current`), deletes/shuts down the probe session (with `kill_now()` fallback), and holds the per-instance `turn` lock until restoration finishes.
  - Updated `Sweep::run` so refused/unconfirmed switches (`Ok(None)`) count as forward progress, mid-batch timeouts retain prior progress, and a single timeout-only pass gets one bounded follow-up (`MAX_CONSECUTIVE_TIMEOUT_PASSES = 1`) before stopping; failed restores stop immediately.
  - Added regression tests covering wholly refused first batches, timeout recovery vs. consecutive-timeout bounding, failed restore stopping, lock-wait outer-deadline accounting, and cancellation-protected restoration before a queued second probe.
- **Review Round 2** (independent read-only review on Gemini 4 Neon (High); local `codex` on this machine returned 401 unauthorized): **approve** (0 P0, 0 P1, 0 P2; 2 non-blocking P3 notes logged for fix-forward: detached URL-auth abort serialization for OMP-named agents and making the Part 3 lock-wait test deadline exceed the reserve before sleeping).

## Verification

- Baseline web tests: `pnpm --filter @goat2/web test src/providers/ModelChip.test.tsx src/providers/modelTraits.test.ts src/providers/defaultSelection.test.ts` passed 41 tests in three files.
- Isolated OMP 19.7.0 ACP smoke test (release binary verified against published SHA-256, local fixture provider advertising Claude Opus 5.5, GPT-6.3 Astra and GPT-6.1 Terra, no live credentials): verified `session/set_config_option` for model and thinking returns per-model choices and persists the chosen level on Claude → GPT → Claude; jsdom `ModelChip` smoke test verified slider index updates and hiding for mode-only models.
- Final code gates:
  - `scripts/disk-preflight.sh`: pass (269 GB free, `dev-machine-check` ok).
  - `cargo fmt --all --check`: pass.
  - `cargo clippy -p goat2-engine-acp -p goat2-host-engines --all-targets -- -D warnings`: pass (0 warnings).
  - `cargo check --workspace --all-targets --locked`: pass.
  - `RUST_TEST_THREADS=4 cargo test -p goat2-engine-acp --lib -- --skip timeout_kills_grandchild_process_group` (752 passed) + `cargo test -p goat2-engine-acp --lib agents::grok_sign_in::tests::timeout_kills_grandchild_process_group -- --exact` (1 passed solo in 0.43s; hangs under parallel FIFO FD contention on macOS, unrelated to #6134).
  - `RUST_TEST_THREADS=4 cargo test -p goat2-engine-acp --test '*'`: all integration test targets passed (0 failures).
  - `RUST_TEST_THREADS=4 cargo test -p goat2-host-engines`: 209 unit + 8 integration tests passed (0 failures).
  - `node scripts/check-discipline.ts`: `discipline: 0 finding(s)`.
  - `pnpm check:ratchets`: pass (`host-core-src-lines` 91,485 / 91,495, +0 lines in `goat2-host-core`).

NOT RUN: Windows host or the reporter's authenticated OMP account (fixture levels verify per-model ACP behavior only); `pnpm -r typecheck` (no TypeScript files changed); `cargo test -p goat2-host` (covered by CI `ci:rust-test`).

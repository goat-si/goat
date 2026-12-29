# Codex 0.180.0 Model Context Window Fallback & Priority Fast-Mode Detection

## Goal
Fix confirmed live-probe drift on `codex 0.180.0` so that:
1. Codex models whose `model/list` entries omit `contextWindow` fall back cleanly to per-slug `context_window` (and `auto_compact_token_limit` when `context_window` is absent/invalid) from `models_cache.json`, enforcing positive safe wire integer bounds (`1..=MAX_SAFE_WIRE_INTEGER`) and degrading gracefully when the cache is missing, oversized, non-file, or corrupt.
2. Fast-capable models advertising `serviceTiers: [{ id: "priority" }]` and/or `additionalSpeedTiers: ["fast" | "ultrafast"]` report `supportsFastMode: true` in Rust (`goat2-engine-codex`) and `hasFast: true` in TypeScript (`@goat2/client`).

## Baseline & Audit Evidence
- Baseline commit: `fe74019ce3b39a95588a15278011a2475d2458b3` (`origin/goat2`, 2026-12-29).
- Observed in pinned schema `crates/goat2-engine-codex/schema/codex-0.180.0/v2/ModelListResponse.json:49-167`: `Model` defines `serviceTiers` and `additionalSpeedTiers`, and omits `contextWindow`.
- Observed in `crates/goat2-engine-codex/src/probe/models.rs:286-298` (baseline): `cache_fetched_at_ms` reads `models_cache.json` solely for `fetched_at` and discards per-model `context_window` and `auto_compact_token_limit`.
- Observed in `crates/goat2-engine-codex/src/probe/models.rs:439-509` and `602-605` (baseline): when `serviceTiers` is non-empty (live `codex 0.180.0` returns `[{ id: "priority", name: "Fast", ... }]`), `tiers` only stores `serviceTiers` ids and `supports_fast_mode` only checks `"fast"` / `"ultrafast"`, dropping `"priority"` and ignoring `additionalSpeedTiers: ["fast"]`.
- Observed in `crates/goat2-engine-codex/src/probe/models.rs:575-583` (baseline): `context_window_tokens` and `max_output_tokens` used `.or_else(...).and_then(Value::as_u64)`, which allowed `0` or values above `MAX_SAFE_WIRE_INTEGER` and short-circuited on explicit JSON `null`.
- Observed in `packages/goat2-client/src/providerManifest.ts:293-305` (baseline): `summarizeModelCapabilities` only checked `serviceTier` option ids `"fast"` / `"ultrafast"`, missing `"priority"` and `additionalSpeedTiers`.

## Decisions
- **Work class / research gate:** C2 revertible fix with confirmed schema + live-cache root cause; no external facts needed beyond pinned `codex 0.180.0` schema and `models_cache.json` format.
- **Where to apply `models_cache.json` fallback:** Read `models_cache.json` once in `crates/goat2-engine-codex/src/probe.rs::discover` via `timeout_at(discovery_deadline, tokio::task::spawn_blocking(...))` after `model_list` finishes (so ChatGPT catalog refresh has already settled and non-ChatGPT logins also benefit), guarded by non-empty `init.codex_home` and at least one model missing `context_window_tokens`. Bounded read (16 MiB cap, regular file check) + per-entry tolerant decoding so corrupt/missing caches never fail probes. Note: best-effort per-slug fallback from `codex_home`; a live cache may carry valid limits with older `fetched_at`.
- **Token limit precedence & bounds:** `model/list` (`contextWindow`, `contextWindowTokens`, `maxContextWindow`) wins when valid; otherwise fallback to `models_cache.json` per-slug `context_window`, then `auto_compact_token_limit`. All values validated to `1..=MAX_SAFE_WIRE_INTEGER`.
- **Fast-mode parity:** Treat `serviceTier` ids `"fast"`, `"ultrafast"`, `"priority"` (case-insensitive) and `additionalSpeedTiers` entries `"fast"`, `"ultrafast"` (case-insensitive) as fast-capable in both Rust (`probe/models.rs`) and TS (`providerManifest.ts`).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/codex-model-context-and-fast` | Codex model context & fast lane | `goat2-engine-codex` probe + `@goat2/client` `providerManifest` | Round 1 reviewed at `1a6a192ab0d66cd88461039a22cf99295f5367bc`; final polish commit pushed (2026-12-29) |

## Verification Proofs
- **Red-first proofs (on baseline `fe74019ce3b39a95588a15278011a2475d2458b3` + new tests):**
  - `cargo test --locked -p goat2-engine-codex --lib codex_0_180_0_priority_and_additional_speed_tiers_enable_fast_mode_and_bound_limits` -> FAILED (`left: None, right: Some(true)`).
  - `cargo test --locked -p goat2-engine-codex --test probe probe_falls_back_to_models_cache_context_limits_and_priority_fast_mode` -> FAILED (`left: None, right: Some(872000)`).
  - `pnpm --filter @goat2/client test -- src/providerManifest.test.ts` -> FAILED (`expected false to be true` on `priority` `serviceTier`).
- **Pre-PR Cross-Model Review (Codex `anthropic/claude-opus-5-6`, `high`):**
  - Round 1 on `1a6a192ab0d66cd88461039a22cf99295f5367bc`: **APPROVED** (0 P0, 0 P1, 3 P2, 6 P3). Addressed devlog update, added `timeout_at(discovery_deadline, ...)` around cache read, removed TS test casts, and added duplicate-slug / non-file unit test.
- **Green verification on final head (re-run after polish):**
  - `scripts/disk-preflight.sh` -> ok (`>= 40 GB` free, kache 2.4.0 ok).
  - `cargo fmt --all -- --check` -> exit 0.
  - `cargo test --locked -p goat2-engine-codex` -> PASS (0 failures across all unit & integration tests).
  - `cargo clippy --locked --all-targets -p goat2-engine-codex -- -D warnings` -> PASS (0 warnings).
  - `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
  - `pnpm --filter @goat2/client typecheck && pnpm --filter @goat2/client test` -> PASS (371/371 test files, 5069/5069 tests).
  - `pnpm check:ratchets` -> PASS (0 regressions; every modified prod `.rs` <= 1,000 lines).
  - `python3 scripts/check-layers.py --manifests` -> PASS (80 crates, 0 violations).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)`.
- `NOT RUN:` full Rust workspace tests (`cargo test --workspace`), live packaged desktop app E2E, live `codex 0.180.0` probe against a real OpenAI account.

## Open Gaps
- Stage 1 PR opened against `goat2` (unmerged per Batch/Train policy; awaits Fast CI & `ci:train` coordinator merge).
- Note for downstream consumers: `crates/goat2-host-bot/src/bot/fast_route.rs` (`fits`) now receives populated Codex `context_window_tokens` where they were previously `None`.

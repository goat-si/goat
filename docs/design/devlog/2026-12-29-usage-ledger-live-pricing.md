# Usage Ledger Live Pinned Pricing Alignment

## Goal
Align the pinned offline model pricing table in `crates/goat2-host-engines/src/providers/usage_ledger/pricing.rs` with live-verified first-party rates (`models.dev/api.json`, matching live `opencode models --verbose` and `devin models` / `muse 1.5.5`), fixing drifted rates (up to 25x off), adding active models not covered by `pricing_fallback.rs`, preventing prefix-suffix mispricing of distinct tiers (`-contributor`, `-free`, `-cyber`), and ensuring existing SQLite rollups and cached wire snapshots automatically re-price when pinned rates change — while keeping every modified/new prod `.rs` file <= 1,000 lines.

## Baseline & Audit Evidence
- Baseline commit: `fe74019ce3b39a95588a15278011a2475d2458b3` (`origin/goat2`), audited 2026-12-29.
- Observed now (`wc -l`, `rg`, `read_file` on `fe74019ce3b39a95588a15278011a2475d2458b3`):
  - `crates/goat2-host-engines/src/providers/usage_ledger/pricing.rs` is 980 lines (inline `#[cfg(test)] mod tests` occupies lines 644–976; `pricing_claude_5_6_tests.rs` is already externalized via `#[path = "..."]`).
  - `crates/goat2-host-engines/src/providers/usage_ledger/pricing_catalog.rs` is 1,290 lines (lines 694–970 LiteLLM parser, lines 1121–1290 inline `#[cfg(test)] mod tests`).
  - `ModelPricing` (`pricing.rs:41-50`) is a flat `Copy` struct with no `context_tiers` field; `pricing_catalog.rs:153-167` sets `context_tiers: Vec::new()` when converting `&ModelPricing`.
  - `pricing_auto_refresh` defaults to `false` (`types.rs:514`), so production offline lookups rely on `MODEL_PRICING` unless a remote catalog refresh or override is explicitly configured.
  - `PricingCatalog::fingerprint()` (`pricing_catalog.rs:580-599`) previously hashed only `overrides` and `cached`, NOT `pinned_model_pricing()`.
  - `pricing_fallback.rs:57-123` only falls back for **strictly newer** versions of known frontier `(family, tier)` tuples (`claude-{opus,sonnet,haiku,fable}`, `gpt-*-{astra,sol,terra}`, `gemini-*-{neon,argon,carbon,hydrogen}`, `grok-*`).
  - `pricing.rs:828`, `pricing.rs:953` previously used `"claude-opus-4-8"` as an unlisted older minor version returning `None`.
  - `pricing_claude_5_6_tests.rs:72-75` asserted stale 5.5 rates (`claude-opus-5-5` at `$5/$25` 10% cache read, `claude-sonnet-5-5` at `$3/$15` 10% cache read).
  - `usage_ledger/tests.rs:1973-1997` (outside write scope) pins exact USD assertions on `gemini-4-neon` (`$2/$0.20/$12`) and `gemini-pro-orchestrator` (`$2/$0.20/$12`).
- Observed now (`curl -fsSL https://models.dev/api.json`, 2026-12-29):
  - Drifted pinned rates confirmed identically against live `models.dev` first-party providers (`openai`, `anthropic`, `xai`):
    - `gpt-6-luna`: `$2.50/$0.25/$15.00` -> `$0.10/$0.01/$0.50` (`cache_write: $0.125`) — 25x–30x drift
    - `gpt-6-astra`: `$1.25/$0.125/$10.00` -> `$10.00/$1.00/$50.00` (`cache_write: $12.50`) — 5x–8x drift
    - `gpt-6-sol`: `$5.00/$0.50/$25.00` -> `$2.00/$0.20/$10.00` (`cache_write: $2.50`) — 2.5x drift
    - `gpt-6.1-terra`: `$2.50/$0.25/$15.00` -> `$1.00/$0.05/$5.00` (`cache_write: $1.25`) — 2.5x–5x drift
    - `gpt-6.2-sol`: `$5.00/$0.50/$25.00` -> `$2.00/$0.10/$10.00` (`cache_write: $2.50`) — 2.5x–5x drift
    - `gpt-6.2-astra` & `gpt-6.3-astra`: `$1.25/$0.125/$10.00` -> `$8.00/$0.40/$40.00` (`cache_write: $10.00`) — 4x–6.4x drift
    - `claude-opus-5-5`: `$5.00/$0.50/$25.00` -> `$4.00/$0.20/$20.00` (`cache_read` 5%, `cache_write` 5m `$5.00`, 1h `$8.00`)
    - `claude-sonnet-5-5`: `$3.00/$0.30/$15.00` -> `$2.00/$0.10/$10.00` (`cache_read` 5%, `cache_write` 5m `$2.50`, 1h `$4.00`)
    - `claude-haiku-5-5`: `$1.00/$0.10/$5.00` -> `$0.10/$0.01/$0.50` base (`cache_read` 10%, `cache_write` 5m `$0.125`, 1h `$0.20`; >100K tier `$0.50/$0.05/$2.50` not represented in flat `ModelPricing`)
    - `claude-fable-5-2`: `$5.00/$0.50/$25.00` -> `$8.00/$0.20/$40.00` (`cache_read` 2.5%, `cache_write` 5m `$10.00`, 1h `$16.00`)
    - `grok-4.7`: `$3.00/$0.75/$15.00` -> `$2.00/$0.50/$6.00`
  - Missing active models confirmed in live `models.dev`:
    - Anthropic: `claude-opus-5` (`$5/$0.50/$25`), `claude-opus-4-8` (`$5/$0.50/$25`), `claude-sonnet-5` (`$2/$0.20/$10`), `claude-fable-5` (`$10/$1.00/$50`), `claude-fable-5-1` (`$10/$0.25/$50`, 2.5% cache read), plus `x-0`/`x.0` aliases (`claude-opus-5-0`, `claude-sonnet-5-0`, `claude-fable-5-0`) matching `model-manifest.claudeAgent.json`.
    - xAI: `grok-4.6` (`$2/$0.50/$6`), `grok-4.5` (`$2/$0.30/$6`), `grok-4.3` (`$1.25/$0.20/$2.50`).
    - OpenAI: `gpt-5.5` (`$5/$0.50/$30`), `gpt-5.6` (`$5/$0.50/$30`, `cache_write: $6.25`), `gpt-5.6-sol` (`$5/$0.50/$30`, `cache_write: $6.25`), `gpt-5.6-terra` (`$2/$0.20/$12`, `cache_write: $2.50`), `gpt-5.6-luna` (`$0.20/$0.02/$1.20`, `cache_write: $0.25`), `gpt-6.1-sol` (`$2/$0.10/$10`, `cache_write: $2.50`).
    - Google: `gemini-helium` (`$1.50/$0.075/$7.50`), `gemini-3.1-flash-lite` (`$0.25/$0.025/$1.50`, emitted by `antigravity_proto.rs:74`), `gemini-3.5-flash-lite` (`$0.30/$0.03/$2.50`).
    - Meta / Muse (`UsageProvider::Other`, matching `provider_scanners.rs:1098`): `muse-spark-1.1` / `1.2` / `1.3` (`$1.25/$0.15/$4.25`), `muse-spark-1.2-contributor` / `1.3-contributor` (`$0.10/$0.002/$0.20`), `muse-ember-1.0` (`$0.10/$0.004/$0.50`), `muse-ember-1.1` (`$0.07/$0.002/$0.35`), `muse-wonder-1.0` (`$4.00/$0.20/$20.00`).

## A-Gate Plan Audit (Codex `anthropic/claude-opus-5-6`, `high`, 2026-12-29)
- Verdict: `NEEDS_CHANGES` (0 P0, 2 P1, 6 P2). All 2 P1s and all in-scope P2s accepted and folded into implementation:
  - **P1 #1 (accepted)**: Include `pinned_model_pricing()` in `PricingCatalog::fingerprint()` (`pricing_catalog.rs`, bumped to `pricing-fp-v2:`) so existing users' SQLite rollups (`<90d`) and cached wire snapshots automatically re-price instead of retaining stale 25x-off costs. To obey the 1,000-line prod `.rs` ratchet (and stay strictly within `usage_ledger/pricing*.rs`, zero overlap with sibling lanes), split `pricing_catalog.rs` (1,290 lines) into `pricing_catalog.rs` (~845 lines) + `pricing_catalog_litellm.rs` (~305 lines) + `pricing_catalog_tests.rs`. Note: frozen `>90d` rollup history survives rebuilds (`ledger_db_tests.rs:1484-1503`) and retains its previously materialized cost.
  - **P1 #2 (accepted)**: Add `"contributor"`, `"free"`, `"cyber"`, `"fable"`, `"astra"`, `"sol"`, `"terra"`, `"luna"` to `DISALLOWED_FALLBACK_SUFFIX_TOKENS` in `pricing.rs`, pin exact rows for `muse-spark-1.2-contributor` and `muse-spark-1.3-contributor` (`$0.10/$0.002/$0.20`), and add regression tests verifying free/cyber/unlisted-tier suffixes return `None`.
  - **P2 #3–#8 (accepted)**: Document offline >100K caveat honestly (`pricing_auto_refresh` defaults to `false`), document `x-ai/grok-4.20` caveat without pinning bare `grok-4.20`, add `claude-{opus,sonnet,fable}-5-0` display aliases, pin bare `gpt-5.6` safely after denying `cyber`/`astra`/`sol`/`terra`/`luna`, note & verify `goat2-host-memory` Dream model selection via `model_price_and_context`, and update `pricing_tests.rs` & `pricing_claude_5_6_tests.rs` explicitly.

## Decisions
1. **Extract inline unit tests & LiteLLM parser so every modified/new prod `.rs` stays <= 1,000 lines**:
   - `pricing.rs` (816 lines) + `pricing_tests.rs` + `pricing_live_rates_tests.rs` + `pricing_claude_5_6_tests.rs`.
   - `pricing_catalog.rs` (855 lines) + `pricing_catalog_litellm.rs` (303 lines) + `pricing_catalog_tests.rs`.
   - Zero sibling-lane overlap (`mcp_list.rs`, `installer_output*.rs`, `settings.rs`, `install_recipes.rs` untouched).
2. **Keep `ModelPricing` flat (`Copy`) and document offline tier limit**: Because `ModelPricing` has no `context_tiers` field and `pricing_auto_refresh` defaults to `false` (`types.rs:514`), `claude-haiku-5-5` above 100K tokens will bill at its `$0.10/$0.01/$0.50` base rate offline (5x below the `>100K` tier) unless a remote catalog refresh is explicitly enabled or static context tiers are added in a follow-up.
3. **Add `standard_pricing_with_cache_write` helper for GPT-5.6 / GPT-6.x**: Matches live `models.dev` 1.25x cache-write billing for `gpt-5.6*` and `gpt-6*` while preserving `cache_write == input` for `gpt-5.5` and older GPT-5.x models.
4. **Hash `pinned_model_pricing()` in `PricingCatalog::fingerprint()` (`pricing-fp-v2:`)**: Ensures existing SQLite `<90d` rollups and cached wire snapshots automatically re-price after pinned rate updates. Frozen `>90d` history survives rebuilds (`ledger_db_tests.rs:1484-1503`) and keeps its prior cost.
5. **Add `"meta/"` and `"x-ai/"` to `PROVIDER_PREFIXES`, check all suffix tokens in `is_safe_prefix_suffix`, and deny distinct-tier suffixes (`contributor`, `free`, `cyber`, `fable`, `astra`, `sol`, `terra`, `luna`)**: Prevents 12.5x–75x overpricing of Muse contributor/free models (including compound suffixes like `-preview-free`), preserves `gemini-4-argon-contributor` (`$4/$0.20/$20`) via an exact row, and prevents 2.5x underpricing of GPT cyber variants.
6. **Add `claude-{opus,sonnet,fable}-5-0` and `claude-{opus,sonnet}-4-0` aliases to `canonical_display_alias`**: Achieves full parity with `crates/goat2-engine-claude/data/model-manifest.claudeAgent.json` (both dashed `-5-0`/`-4-0` and dotted `-5.0`/`-4.0` forms).
7. **Keep existing Gemini 2.5/3.5–3.8/4 pinned rows unchanged in this lane**: Deliverable 2 scoped updates to GPT-6.x, Claude 5.5/Fable 5.2, and Grok 4.7 (plus adding `gemini-helium`). `usage_ledger/tests.rs:1975,2001` (outside write scope) pins exact USD assertions on `gemini-4-neon` and `gemini-pro-orchestrator`; the remaining Gemini rows (`gemini-4-{hydrogen,argon,carbon}`, `gemini-3.{5..8}-flash`, `gemini-2.5-pro`) are tracked explicitly in Open Gaps for a dedicated Gemini pricing pass.
8. **Note `model_price_and_context` -> Memory Dream ranking impact**: `providers/mod.rs:236-238` feeds `lookup_pricing(model).map(|p| p.input_per_million)` into `goat2-host-memory` Dream candidate ranking; cheaper `gpt-6-luna`, `claude-haiku-5-5`, and `muse-*` rows may rank higher as Tier 1 low-cost models.

## C-Gate Review (Codex `anthropic/claude-opus-5-6`, `high`, `full-access`, 2026-12-29)
- Round 1 on `43e9b6e7994b`: **`APPROVE`** (0 P0, 0 P1, 4 P2, 5 P3).
- Pre-PR P2/P3 polish applied before push/bundle:
  - P2 #2: Pinned exact `grok-4.20-0309-reasoning`, `grok-4.20-0309-non-reasoning`, `grok-4.20-multi-agent-0309` (`$1.25/$0.20/$2.50`) without affecting `grok-4.8`/`grok-5` fallback to `grok-4.7`.
  - P2 #3: Pinned exact `gemini-4-argon-contributor` (`$4.00/$0.20/$20.00`) so denying `contributor` does not drop its estimate.
  - P3 #6: Hardened `is_safe_prefix_suffix` to check every suffix token against `DISALLOWED_FALLBACK_SUFFIX_TOKENS` (blocking compound suffixes like `muse-spark-1.3-preview-free` while preserving `-preview-06-05`).
  - P3 #7: Added positive control (`read_cached_wire_snapshot_fast(&cfg).is_some()`) before DB tampering in the fingerprint repricing test.
  - P3 #8: Added `claude-opus-4-0` and `claude-sonnet-4-0` aliases alongside `5-0`.
  - P2 #1, #4 & P3 #9: Corrected devlog line counts, ratchet wording (`115 / 118`, `scripts/ratchets.json` unchanged), Gemini open-gap list (including `gemini-2.5-pro`), and `pricing_fallback.rs` scope note.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/usage-ledger-live-pricing` | usage-ledger live pricing lane | `crates/goat2-host-engines/src/providers/usage_ledger/pricing*.rs`, devlog | `fe74019ce3b` (baseline) -> `43e9b6e7994b` (C-Gate R1 APPROVE, 2026-12-29) -> follow-up P2/P3 polish tip |

## Verification Proofs
- Red-first proof (on baseline `fe74019ce3b` + `pricing_live_rates_tests.rs` before production fixes):
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-engines live_rates_tests` -> **FAILED 4/4** (`gpt-6-luna` 25x drift `$2.50` vs `$0.10`, missing `claude-opus-5`, missing `muse-spark-1.2-contributor`, unchanged `PricingCatalog::fingerprint()` `"df76265cc9ecb4a8"`).
- C-Gate R1 commit `43e9b6e7994b`:
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-engines usage_ledger` -> **126 passed, 0 failed**.
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-engines price_context` -> **1 passed, 0 failed**.
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-memory dream` -> **207 passed, 0 failed**.
  - `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -p goat2-host-engines -- -D warnings` -> **PASS (0 warnings)**.
  - `cargo fmt --all -- --check` -> **PASS**.
  - `pnpm check:ratchets` -> **PASS** (14,125 files scanned; `rust-file-lines-over-1000` at `115 / 118` with `scripts/ratchets.json` unchanged, `pricing_catalog.rs` split dropped 1 file below 1,000 lines).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> **PASS (0 findings)**.
  - `python3 scripts/check-layers.py --manifests` -> **PASS** (80 crates, 0 without a layer, 0 violations).
  - `find target -name '*.dSYM' | wc -l` -> **0**.
- Post-polish verification (after C-Gate R1 P2/P3 fixes):
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-engines usage_ledger` -> **126 passed, 0 failed**.
  - `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-engines price_context` -> **1 passed, 0 failed**.
  - `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -p goat2-host-engines -- -D warnings` -> **PASS (0 warnings)**.
  - `rustfmt --edition 2024 --check` on all touched `pricing*.rs` -> **PASS**.
  - `python3 scripts/check-layers.py --manifests` -> **PASS** (80 crates, 0 violations).
  - `find target -name '*.dSYM' | wc -l` -> **0**.
  - Line counts: `pricing.rs` = 816 lines, `pricing_catalog.rs` = 855 lines, `pricing_catalog_litellm.rs` = 303 lines (all modified/new prod `.rs` <= 1,000 lines).
  - `NOT RUN:` full workspace `cargo test --workspace`; re-run of `goat2-host-memory dream` and `pnpm check:ratchets` after the P2/P3 polish commit (only `pricing.rs` + `pricing_live_rates_tests.rs` + devlog changed; `pricing.rs` remains 816 lines <= 1,000 with 0 unwraps/todos, and `gemini-4-argon-contributor`/`grok-4.20-*`/`claude-*-4-0` do not alter Dream model rankings tested at `43e9b6e7994b`); Electron/Web/Mobile UI tests (no UI/TS/Swift/Kotlin changes).

## Open Gaps
- Offline pinned `ModelPricing` does not carry `context_tiers` (`>100K` for `claude-haiku-5-5`, `>200K` for `grok-4.5/4.6/4.7`, `>272K` for `gpt-5.5/5.6/6.*`). Because `pricing_auto_refresh` defaults to `false`, `claude-haiku-5-5` above 100K tokens bills 5x low offline until remote refresh or static context tiers are added.
- Frozen `>90d` usage history in SQLite survives rollup rebuilds (`ledger_db_tests.rs:1484-1503`) and retains its previously materialized cost.
- Bare `grok-4.20` (un-dated) is still interpreted by `pricing_fallback.rs:117-122` as `(4, 20) > (4, 7)` (while the live dated/tiered IDs `grok-4.20-0309-reasoning`, `grok-4.20-0309-non-reasoning`, `grok-4.20-multi-agent-0309` are now pinned at `$1.25/$0.20/$2.50`). Also `pricing_fallback.rs:3-5` still cites `claude-opus-4-8` in its doc comment and `pricing_fallback.rs:74` does not yet include `luna` in GPT newer-version fallback; `pricing_fallback.rs` was kept untouched to stay minimal relative to the lane's original scope.
- Existing Gemini pinned rows not listed in Deliverable 2 still differ from live `models.dev` `google` rates: `gemini-4-neon` (`$2/$12` vs `$3/$15`, pinned by `usage_ledger/tests.rs:1975,2001`), `gemini-4-argon` & `gemini-4-carbon` (`$1.25/$10` vs `$4/$20`), `gemini-4-hydrogen` (`$0.30/$2.50` vs `$1.50/$7.50`), `gemini-3.{5..8}-flash` (`$0.50/$3` vs `$1.50/$7.50`), and `gemini-2.5-pro` (`$1.25/$10` vs `$1.50/$7.50`). Tracked for a dedicated Gemini pricing follow-up that also updates `usage_ledger/tests.rs`.
- `gpt-5.5-pro` (`$30/$180` in `models.dev` `openai` without `cache_read`, `$30` `cache_read` in `opencode`, vs `$3.00` convention on `gpt-5.4-pro`) left unpinned pending cache-read clarification.

# 2026-12-11 — P0 Usage Overhaul (Antigravity Dedup, All-Provider External Logs, 0ms Rollup Ledger, Daily Chart Redesign)

- **Branch**: `goat/85916a2b`
- **Base**: `origin/goat2` (`d65b99f2c6e1a000ea5c05166ae99d4e3c8b147d`)
- **Work Class**: C3/C4 (crosses Rust host engines, SQLite schema migration, shared packages, Web & Mobile UI)
- **Hard ToS Boundary**: Zero reads of private Antigravity auth/OAuth/credential files; strict pre-stat/pre-open exclusion of auth/credential paths and symlinks (`is_sensitive_auth_path`) with synthetic negative tests. Uses only sanctioned host-emitted usage outputs (`agy -p /usage --output-format json`, local CLI session/conversation logs, `subscribe_fleet_usage` frames, `codex app-server` protocol messages).

## 4-Layer Wiring Summary

1. **Antigravity `0% left` Unattributed Dedup (Web + Mobile Parity)**
   - `packages/usage-model/src/rollingAccountDedup.ts`: shared rolling-reset clustering helper (ignores untouched `usedPercent === 0` / null-reset windows, `±2s` tolerance for non-Codex providers, exact-second separation for Codex, preserves `native` vs `custom` route and plan separation).
   - `apps/web/src/usage/fleetAccountQuota.ts`: allows `native` `fleetUsage` readings to fold via shared rolling-reset dedup.
   - `apps/mobile/src/features/usage/inferredLimitAccounts.ts` + `apps/mobile/src/features/usage/UsageLimitsPooled.tsx`: mobile parity for multi-machine unattributed rolling-reset folding without touching lifted `packages/v1/`.
   - `apps/web/src/v1/seam/components/chat/ThreadDetailsTelemetry.tsx` + `apps/mobile/src/features/usage/UsageLimitsPooled.tsx`: composite quota window labels (`Claude and GPT models · Weekly` / `· 5-hour`) split into a truncatable prefix and non-shrinking cadence suffix so `Weekly` and `5-hour` always stay visible.

2. **All-Provider External Token Usage Completeness & Codex Quota**
   - `crates/goat2-host-engines/src/providers/usage_ledger/`:
     - **Codex**: scans `~/.codex/sessions`, `~/.codex/archived_sessions`, `CODEX_HOME`, and `<data_dir>/providers/codex/**/{sessions,archived_sessions}`; parses `token_usage_record` + `cache_write_input_tokens`; deterministic `dedup_key` prevents archived/active double-counting.
     - **Claude Code**: comma-separated `CLAUDE_CONFIG_DIR` (trimmed + `~` expanded), `~/.claude/projects`, `~/.config/claude/projects`, `<data_dir>/providers/claude/*/projects`, nested `subagents/agent-*.jsonl`, 5m + 1h cache writes.
     - **Antigravity**: `~/.antigravity`, `~/.gemini/antigravity`, `~/.gemini/antigravity-cli`, `ANTIGRAVITY_HOME`, `<data_dir>/providers/antigravity/**/conversations/*.db` (WAL-visible `mode=ro`, non-usage subdir skip, WAL stamp mtime fast-path, pre-stat/pre-open auth/credential & symlink-escape exclusion).
     - **Gemini CLI**: `~/.gemini`, `GEMINI_CLI_HOME`, `GEMINI_HOME`.
     - **OpenCode**: `~/.local/share/opencode`, `OPENCODE_DATA_DIR`, `XDG_DATA_HOME`, macOS `~/Library/Application Support/opencode`.
     - **Cursor**: `~/.cursor`, `CURSOR_CONFIG_DIR`, `CURSOR_DATA_DIR`, `acp-sessions/*/store.db` (WAL-visible `mode=ro`).
     - **Grok**: `~/.grok`, `GROK_HOME`, `_x.ai/session/update` `turn_completed` + multi-model `modelUsage` + `cachedReadTokens` + `cacheCreationTokens` + `costUsdTicks` (`1e10` ticks/USD -> `i128` pico-dollars `× 100`), skipping history/rewind JSONL.
     - **Pi / OMO**: `PI_CODING_AGENT_*`, `OMO_CODING_AGENT_*`, `OMP_CODING_AGENT_DIR`, `SENPI_CODING_AGENT_DIR`, OMO `settings.json` `sessionDir`.
     - **Muse**: `~/.muse/sessions/**/session.jsonl`, `MUSE_HOME`, `model_completed` / `automated_review_completed` (v1 provenance recorded in `docs/PROVENANCE.md`).
     - **Persisted direct events**: `active = -1` SQLite cursor row + `record_run_token_usage` wired from `crates/goat2-host-core/src/core/actor/finish.rs` so host restarts preserve engine-emitted usage for providers without local session logs.
   - `crates/goat2-engine-codex/` + `crates/goat2-host-engines/src/providers/usage.rs`: tolerate optional `rateLimits` when `rateLimitsByLimitId` is present; capture live post-turn `account/rateLimits/updated` notifications on routed/custom Codex sessions while keeping pre-turn probe guards intact.

3. **Unified 0ms SQLite Materialized Rollup Pipeline**
   - `crates/goat2-host-engines/src/providers/usage_ledger/ledger_db.rs` + `ledger_db_rollup.rs`: additive SQLite migration adding `idx_events_ts_provider`, materialized `rollup_session_buckets` (30-min UTC buckets with exact `i128` pico-dollars), `rollup_resolved_keys`, `dir_mtimes`, and `cached_wire_snapshot`.
   - O(delta) incremental rollup updates with prefix-diff event writes; directory mtime-skip with symlink-safe known-file statting (`symlink_metadata` + root containment check) so historical directory appends are never missed and symlink swaps cannot escape admitted roots.
   - `service.rs`: stale-while-revalidate 0ms first paint from persisted SQLite rollup/cache serialized under `publish_lock` alongside scans and direct-event publications; lightweight `WireSnapshot` retained across 120s idle release.

4. **Daily Usage Chart Bug Fix & `$dev-design` Redesign (Web + Mobile)**
   - Fixed three chart rendering bugs: single-day `Today` 0-path guard, timezone day-boundary clipping (`packages/usage-model/src/ledgerChart.ts`), and stale/clock-skewed snapshot clipping (anchored to `usageLedger.generatedAt`).
   - Web: `apps/web/src/v1/seam/goat2/usage/UsageDailyChart.tsx` wired into `TokensCostView.tsx` (stacked daily bars, proportional segments, Y-axis scale + compact labels, centered X-axis labels, hover/focus breakdown tooltip, tabular numerals, neutral chrome, Light/Dark parity, all 9 i18n locales updated for `usage.tokens.dayColumn` & `usage.tokens.totalColumn`).
   - Mobile: `apps/mobile/src/features/usage/UsageDailyChart.tsx` & `UsageDailyChart.ios.tsx` (proportional stacked daily bars, Y-axis scale, tap-to-inspect breakdown tooltip).

## Independent Review Log (Codex `gpt-6.1-terra`, `high`)

- **Round 1 (`NO-GO`)**:
  - P0 (Antigravity SQLite reads) — clarified under owner directive authorizing local conversation-history DBs with zero auth/credential reads.
  - P1 (`reconcile_legacy` clearing `active = -1` direct events on legacy checkpoint re-import) — fixed in `ledger_db.rs` (preserves `active = -1` transactionally + invalidates rollups) with regression test in `ledger_db_tests.rs`.
  - P1 (dir mtime-skip missing in-place appends in historical `YYYY/MM/DD` dirs) — fixed in `scanner/mod.rs` by statting known files inside skipped dirs with regression test in `ledger_db_tests.rs`.
  - P2 (`hydrate_persisted_if_cold` vs concurrent scan TOCTOU) — fixed via `publish_lock` in `service.rs`.
  - P2 (per-segment minimum height causing stacked bar overflow) — fixed in Web & Mobile `UsageDailyChart.tsx` (proportional stacks).
  - P3 (v1 Muse lift provenance row) — added in `docs/PROVENANCE.md`.
- **Round 2 (`NO-GO`, 1 P1 + 1 symlink guard + 1 P2)**:
  - P1 (broad `~/.antigravity` / explicit root scan lacked pre-stat/pre-open exclusion of auth/credential DBs & JSONLs and symlink escape checks) — fixed in `scanner/discover.rs` (`is_sensitive_auth_path`, `antigravity_db_allowed`, symlink containment) with synthetic negative fixtures (`auth.db`, `credentials.jsonl`, symlink escape) in `tests.rs`.
  - Symlink follow bug in `scanner/mod.rs` historical known-file stat (`std::fs::metadata(key)`) — fixed to use `std::fs::symlink_metadata`, reject symlinks, and verify root containment with regression test in `ledger_db_tests.rs`.
  - P2 (`record_direct_event` not serialized under `publish_lock` and `hydrate_persisted_if_cold` not checking `persisted_hydrated`) — fixed in `service.rs` by serializing all snapshot publications under `publish_lock` and guarding hydration with both `has_scanned` and `persisted_hydrated`.

## Verification Receipts

- `scripts/disk-preflight.sh`: PASS (`656 GB free`, `kache 2.4.0`)
- `cargo fmt --check`: PASS
- `cargo clippy -p goat2-host-engines -p goat2-engine-codex -p goat2-contracts --all-targets -- -D warnings && cargo clippy -p goat2-host-core --lib -- -D warnings`: PASS (0 warnings)
- `cargo test -p goat2-host-engines usage_ledger -- --nocapture`: PASS (`69 passed; 0 failed`)
  - 250k-event SQLite benchmark (debug unoptimized): `rollup=5.53ms vs legacy_full_scan=3174.11ms (speedup=574.1x)` with bit-for-bit exact equality
- `cargo test -p goat2-host-engines --test usage_ledger_sqlite_memory -- --nocapture`: PASS (`database scan peak 0.26 -> 0.70 MiB, held after scan 0.04 -> 0.38 MiB; snapshot peak 0.17 -> 0.17 MiB; legacy import peak 0.29 -> 0.38 MiB`)
- `cargo test -p goat2-engine-codex --test usage`: PASS (`13 passed; 0 failed`)
- `cargo test -p goat2-engine-codex --test probe rate_limits`: PASS (`7 passed; 0 failed`)
- `cargo test -p goat2-engine-codex --test engine routed`: PASS (`1 passed; 0 failed`)
- `pnpm --filter @goat2/usage-model test`: PASS (`6 files, 51 passed`)
- `pnpm --filter @goat2/client test`: PASS (`119 files`)
- `pnpm --filter @goat2/web exec vitest run --project unit src/usage/fleetAccountQuota.test.ts src/usage/usageSources.test.ts src/v1/seam/goat2/usage/usageLedger.test.tsx src/v1/seam/goat2/usage/usage.test.tsx src/v1/seam/components/chat/ThreadDetailsTelemetry.test.tsx`: PASS
- `pnpm --filter @goat2/web exec vitest run --project browser src/v1/seam/components/chat/ThreadDetailsTelemetry.browser.test.tsx`: PASS (Chromium 280px card + popover suffix unclipped verification)
- `pnpm --filter @goat/mobile exec vitest run --project unit src/features/usage/inferredLimitAccounts.test.ts && pnpm --filter @goat/mobile exec vitest run --project react src/features/usage/UsageDailyChart.test.tsx src/features/usage/UsageLimitsPooled.test.tsx src/features/usage/UsageRouteScreen.test.tsx`: PASS (`4 files, 13 passed`)
- `pnpm --filter @goat2/web exec playwright test e2e/usage.spec.ts e2e/usage-fleet.spec.ts`: PASS (`6 passed`, Light & Dark screenshots inspected)
- `pnpm -r typecheck`: PASS
- `pnpm check:ratchets`: PASS (`native-title-tooltips: 0/0`, `host-core-src-lines: 152046/152090`, `rust-file-lines-over-1000: 134/136`, 0 regressions)
- `pnpm check:i18n`: PASS (`9 languages, 8959 keys, 0 missing keys, 0 problems`)
- `pnpm check:parity`: PASS
- `python3 scripts/v1-lift.py --check`: PASS
- Mobile iOS Simulator (`GOAT Dev iPhone`, Release Hermes `GOAT2Dev.app`, `codesign --verify --deep --strict`): PASS — paired over Pen 2 (`scripts/mobile-paired-e2e.ts --platform ios --device "GOAT Dev iPhone" --route settings/usage`) against branch-built `goat2-host`, navigated to `Tokens & cost` via GOAT Phone Use (`screen.phone()`), verified live render with `0` React JS errors (`com.facebook.react.log`), shut down simulator and cleaned derived data.
- `NOT RUN:` Android emulator (`goat-dev`) UI pass and cross-platform full CI (left for coordinator tip dispatch per `AGENTS.md`).

# 2026-12-12 — Agentic Multi-Turn Dreaming, Prominent Memory Tab Model Picker & Legacy Cleanup Migration

- **Branch:** `feat/agentic-dreaming-and-model-picker`
- **Base SHA:** `92a35ec4152` (`origin/goat2`)
- **Work Class:** C4 (wire/settings contracts, sandboxed engine execution, memory consolidation & migration, UI)

## Goal

Upgrade GOAT 2's Dreaming pipeline from a dormant single-turn proposal stub (stuck in Tier 0 because `authorized_providers` defaulted empty with no UI wiring, and blocked `codex`) into a true **multi-turn, sandboxed Agentic Dreaming runner** with:
1. **2-Stage Hybrid Model Routing + Priority Auto Chain + Lightweight Sub-Model Auto-Discovery:**
   - Stage 2 (Background Multi-Turn Dreaming): `codex/gpt-6-luna` -> `claudeAgent/claude-haiku-5-5` -> `antigravity/gemini-4-hydrogen` -> lowest-cost/lightweight eligible chat sub-model across any ready/authenticated provider -> honest Tier 0 deterministic fallback with `fallbackReason`.
   - Stage 1 (`resolve_extraction_model`): prefers the active session model to preserve prompt-cache hits before falling back to the lightweight priority chain.
2. **Memory-Only Sandboxed Multi-Turn Agent:**
   Spawns an ephemeral engine session (`RuntimeMode::ApprovalRequired`, empty private scratch `cwd`, zero external MCP servers, zero native subagents, zero shell/browser/CUA skills, `DREAM_AGENTIC_MAX_UNCACHED_TOKENS = 250_000`) connected ONLY to an ephemeral loopback MCP server (`127.0.0.1:0`, single-use 256-bit random Bearer token verified in constant time) exposing strictly 4 staged memory tools (`memory_list`, `memory_read`, `memory_search`, `memory_edit`), with a fail-closed permission firewall declining all non-MCP command/file/network/elicitation requests.
3. **GOAT 2 Safety Gates Preserved & Strengthened:**
   Every agent-staged edit passes secret/PII refusal, tombstone anti-resurrection, anti-junk slug guard, L1 char budgets (`USER.md <= 2,000`, `MEMORY.md <= 2,500`), claim-level diff gate (0 silent Current drops, 0 History deletes; allows `Superseded:`/`Replaced:`/`Archived:` + provenance suffixes when moving prior Current claims to History), shrink guard, optimistic SHA-256 check, L1 approval covering BOTH `MEMORY.md` and `USER.md`, atomic `.dream/<runId>/` staging, and `.history/runs.jsonl` 1-click revert.
4. **One-Time Idempotent Legacy Store Cleanup Migration (`cleanupMigrationVersion: 0 -> 1`):**
   Pre-20261212.2 stores deserialize `.dream/cursor.json` with `cleanupMigrationVersion = 0` (triggering one audit/cleanup pass even when `completedSessionsSinceDream == 0`, then marking `1` monotonically so subsequent runs are no-ops):
   - Offline/Tier 0 safe deterministic pre-cleanup re-keys broken dash-only markers (`<!-- fact:--------- -->`) to canonical slugs, collapses only exact duplicates (never deletes unique facts), and stages removal of provably broken dream-owned `USER.md` stubs through L1 approval.
   - Agentic Store Audit mode inspects flagged pages (`USER.md`, `MEMORY.md`, `tasks/open.md`, junk slugs, broken facts), cleans junk/misrouted entries, preserves cross-file relocations via `CleanupGateOptions`, and keeps silent unique-fact drops and `## History` deletions blocked.
5. **Prominent Top-of-Memory-Tab `ModelChip` UX (`$dev-design`):**
   `MemoryDreamingBar` directly below `MemorySettingsHeader` in `MemorySettingsPage` exposes GOAT 2's exact `<ModelChip variant="field" popupAlign="end" />` (wrapped in `<RemoteProvidersScope>` for remote machines), `Auto | Local` segmented control, neutral `Agentic | Deterministic` status badge, GOAT `<Tooltip>` with resolved model & fallback chain, last-run telemetry, and `Dream now` / `Cancel` controls.

## 4-Layer Vertical Wiring

| Layer | Files | Responsibility |
|---|---|---|
| **1. Contracts & Client** | `crates/goat2-contracts/src/{memory.rs,settings.rs,subscribe/client_frame_settings_projects.rs}`, generated `packages/contracts-rs/`, `packages/goat2-client/src/{memoryFeed.ts,memoryParsers.ts,settings.ts}` | `MemoryDreamModelMode`, `MemoryDreamModelConfig`, `HostSettings.memory_dream_model`, boxed `UpdateSettings.memory_dream_model`, additive telemetry + `pending_l1_approvals` on `MemoryStatusSnapshot` & `MemoryDreamReport`, `MemoryPendingL1Approval.path`. |
| **2. Dream Core, Sandbox & Migration** | `crates/goat2-host-memory/src/memory/dream/{model_rank.rs,model_tier.rs,agentic.rs,agentic_mcp.rs,cleanup_migration.rs,claim_gate.rs,l1_plan.rs,recovery.rs,stores.rs,transaction.rs,agentic_tests.rs}`, `crates/goat2-host-memory/src/memory/service/{policy.rs,dreams.rs,store_ops.rs}` | Priority 1-3 + lightweight sub-model resolver + Stage 1 extraction router; `DreamMemorySandbox` (4 staged tools + claim-gate feedback); ephemeral loopback `rmcp` MCP server + fail-closed permission firewall + `install_dream_bridge`; one-time `cleanupMigrationVersion: 0 -> 1` migration; `USER.md` + `MEMORY.md` L1 approval queue. |
| **3. Host Core Wiring** | `crates/goat2-host-core/src/core/{host_open.rs,host_services.rs,commands/execute_8_9_14.rs}`, `crates/goat2-host-core/src/ws/remote_settings.rs`, `crates/goat2-host-core/src/memory/agentic_dream.rs` | `HostDreamLookup` + `install_dream_bridge` + live provider status watcher; settings persistence & remote settings sanitization; end-to-end `Host` test exercising `codex/gpt-6-luna` via loopback MCP & firewall. |
| **4. Web UI (`$dev-design`)** | `apps/web/src/settings/memory/{MemoryDreamingBar.tsx,MemoryDreamingBar.test.tsx,MemoryDreamReviewCard.tsx,MemoryScopedView.tsx,memoryPageHelpers.ts}`, `apps/web/src/settings/MemorySettingsPage.tsx`, `apps/web/src/host/{memory.ts,fakeMemory.ts,fake-host/commands-start.ts}`, `apps/web/src/i18n/translations/*/settings.memory.json` (9 locales) | Top-of-Memory-tab `MemoryDreamingBar` with exact `ModelChip`, `Auto | Local` controls, resolved model + fallback chain tooltip, execution telemetry, multi-file L1 review badge, light+dark Playwright visual proof. |

## Verification Log (Pre-Review Local Gates)

- `bash scripts/disk-preflight.sh` -> PASS (`351 GB free`, `kache 2.4.0` ok)
- `cargo fmt --all -- --check` -> PASS
- `cargo clippy -p goat2-contracts -p goat2-memory -p goat2-host-memory -p goat2-host-core -p goat2-host-ports -p goat2-host-ws -p goat2-host-cli --all-targets -- -D warnings` -> PASS (0 warnings)
- `cargo test -p goat2-contracts --test generated --test memory_contract --test roundtrip` -> PASS (`generated` 6/6, `memory_contract` 9/9, `roundtrip` 45/45)
- `TMPDIR=/private/tmp cargo test -p goat2-memory --lib` -> PASS (75/75; untouched `tests/memory_v3_external.rs:143` fails on macOS `/etc -> private/etc` symlink)
- `cargo test -p goat2-host-memory --lib dream` -> PASS (112/112, including legacy cleanup migration idempotency + revert + agentic store audit)
- `cargo test -p goat2-host-core --lib agentic_dream && cargo test -p goat2-host-core --lib dream_tier_wiring_tests` -> PASS (2/2)
- `pnpm -r typecheck` -> PASS (all 19 packages including `apps/mobile`)
- `pnpm --filter @goat2/web exec vitest run src/settings/memory/MemoryDreamingBar.test.tsx src/settings/memory/MemoryConfigureTab.test.tsx src/host/memory.test.ts` -> PASS (23/23)
- `pnpm --filter @goat2/client exec vitest run src/settings.test.ts src/memoryFeed.test.ts` -> PASS (21/21)
- `pnpm --filter @goat2/web exec playwright test e2e/memory-v3.spec.ts` -> PASS (2/2; Light + Dark screenshots visually inspected and saved outside git for PR upload)
- `pnpm check:i18n` -> PASS (9 locales, 10,197 keys, 0 missing, 0 hardcoded)
- `pnpm check:ratchets` -> PASS (0 regressions; `host-core-src-lines: 119762 / 119810`)
- `python3 scripts/check-layers.py --manifests` -> PASS (58 crates, 0 violations)
- Cleanroom grep (`crates/ packages/ apps/`) -> 0 hits; `.dSYM` count -> 0

### NOT RUN
- Live external cloud LLM API run against real `codex`/`claudeAgent`/`antigravity` endpoints (covered via deterministic fake `EngineFactory` + real loopback `rmcp` MCP server + permission firewall integration test).
- `apps/mobile` iOS Simulator boot (0 runtime edits under `apps/mobile/`; typechecked cleanly via `pnpm -r typecheck`).

## Independent Review & Merge Tracking
- Round 1 Neon × Neon review: pending launch.
- `origin/goat2` sync (after PR 1 `thr_7ad1b284` lands): pending.

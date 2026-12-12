# 2026-12-12 — Agentic Multi-Turn Dreaming, Prominent Memory Tab Model Picker & Legacy Cleanup Migration

- **Branch:** `feat/agentic-dreaming-and-model-picker`
- **Base SHA:** `2b2d7e5aa51` (`origin/goat2`, including merged PR #5494)
- **Implementation & Review Commits:**
  - `a022bab5e10` — Initial 4-layer implementation
  - `4001156672b` — Round 1 Neon review fixes (all 3 P0 + 6 P1, real driver strict MCP sandboxes)
  - `b3822edca28` — Clean merge of `origin/goat2` (`2b2d7e5aa51`, PR #5494)
  - `f9eb88e07e6` — Round 2 Neon P1-A/P1-B fixes + Codex strict-MCP dotted-key fail-closed check
- **Work Class:** C4 (wire/settings contracts, strict MCP driver sandboxes, memory consolidation & migration, UI)

## Goal

Upgrade GOAT 2's Dreaming pipeline from a dormant single-turn proposal path into a true **multi-turn, sandboxed Agentic Dreaming runner** with:
1. **Priority Auto Chain + Lightweight Sub-Model Auto-Discovery + Explicit Picker Override:**
   - Default `Auto` priority order: `codex/gpt-6-luna` -> `claudeAgent/claude-haiku-5-5` -> `antigravity/gemini-4-hydrogen` -> lowest-cost/lightweight eligible chat sub-model across any ready/authenticated provider supporting strict MCP isolation -> honest Tier 0 deterministic fallback with localized `fallbackReason`.
   - Users can override to any model via GOAT 2's exact `ModelChip` (`ProviderModelPicker`) or switch to `Local` (`deterministic_only`) in one click.
2. **Real Driver-Enforced Strict MCP Memory-Only Sandbox (`EngineFactory::supports_strict_mcp_session`):**
   - Fail-closed default (`false`) on `EngineFactory`. Only drivers implementing and testing strict MCP isolation opt in:
     - `codex`: reads `config/read` (fail-closed if unreadable or any user MCP server has an empty/dotted/whitespace key), disables all user MCP servers, disables `features.{connectors,plugins,apps,hooks,codex_hooks,shell_tool,unified_exec}`, attaches only ephemeral `mcp_servers.goat` with `enabled_tools`, declines command/file/permission approvals, and strictly filters `UserInput` & `Elicitation` to verified `goat` allowed tools (empty cancel answers on non-match so sessions never hang).
     - `claudeAgent`: enforces `!has_managed_mcp_config()`, ignores user `launch_args`, forces `PermissionMode::Default`, `--tools ""`, `--strict-mcp-config`, `--disable-slash-commands`, `--allowedTools mcp__goat__<t>`, `disableAllHooks: true`, and strict `can_use_tool` allowlist.
     - `antigravity` (ACP): disables all native tools, clears `ClientCaps` `fs`/`terminal`, refuses non-permission agent requests, and bypasses `operation_disposition` to allow only verified `ToolIdentity { server == "goat", tool in allowed_tools }`. Other ACP flavors (`grok`, `fx`, `cursor`) and `opencode` fail closed `false`.
   - Ephemeral loopback MCP server (`127.0.0.1:0`, single-use 256-bit random Bearer token verified in constant time) exposes strictly 4 staged memory tools (`memory_list`, `memory_read`, `memory_search`, `memory_edit`), with cancel-aware `Notify` + bounded `interrupt`/`shutdown`.
3. **GOAT 2 Safety Gates Preserved & Strengthened:**
   - Every agent-staged edit passes secret/PII refusal, tombstone anti-resurrection, anti-junk slug guard, L1 char budgets (`USER.md <= 2,000`, `MEMORY.md <= 2,500`), claim-level diff gate (0 silent Current drops, 0 History deletes), shrink guard, optimistic SHA-256 checks (Stage 3 + locked Stage 4), multi-file L1 approval covering BOTH `MEMORY.md` and `USER.md` (atomic `write_family_v2` commit preserving unwritten items on partial failure), atomic `.dream/<runId>/` staging, and `.history/runs.jsonl` 1-click revert.
4. **One-Time Idempotent Legacy Store Cleanup Migration (`cleanupMigrationVersion: 0 -> 1`):**
   - Pre-20261212.2 stores deserialize `.dream/cursor.json` with `cleanupMigrationVersion = 0` (triggering one audit/cleanup pass even when `completedSessionsSinceDream == 0`), advancing monotonically to `1` only when `skipped_paths.is_empty()` and an attempted agentic audit actually ran in agentic mode.
   - Phase A commits self-contained/additive plans first; Phase B verifies deferred non-L1 relocation sources strictly against already-on-disk non-L1 files (never unapproved `pending_l1_list`); Stage 4 pending L1 validation verifies against on-disk non-L1 files.
5. **Prominent Top-of-Memory-Tab `ModelChip` UX (`$dev-design`):**
   - `MemoryDreamingBar` directly below `MemorySettingsHeader` in `MemorySettingsPage` (plus `MemoryRemoteScopeView` in `MemoryScopedView.tsx`) exposes GOAT 2's exact `<ModelChip variant="field" popupAlign="end" />`, `Auto | Local` segmented control, neutral `Agentic | Deterministic` status badge, GOAT `<Tooltip>` with resolved model & fallback chain, localized Rust `fallbackReason` messages (9 locales), last-run telemetry, multi-file L1 review card (`MemoryDreamReviewCard.tsx`), and `Dream now` / `Cancel` controls.

## 4-Layer Vertical Wiring

| Layer | Files | Responsibility |
|---|---|---|
| **1. Contracts & Client** | `crates/goat2-contracts/src/{memory.rs,settings.rs,subscribe/client_frame_settings_projects.rs}`, generated `packages/contracts-rs/`, `packages/goat2-client/src/{memoryFeed.ts,memoryParsers.ts,settings.ts}` | `MemoryDreamModelMode`, `MemoryDreamModelConfig`, `HostSettings.memory_dream_model` (coexisting with PR #5494 `memory_dream_authorized_providers`), boxed `UpdateSettings.memory_dream_model`, additive telemetry + `pending_l1_approvals` + `MemoryDreamPendingApproval.approvals`, `MemoryPendingL1Approval.path`. |
| **2. Strict MCP Engine Drivers** | `crates/goat2-engine-api/src/lib/factory.rs`, `crates/goat2-engine-codex/src/{approvals.rs,protocol/client.rs,engine/start.rs,engine/actor_turns.rs}`, `crates/goat2-engine-claude/src/{launch/build.rs,engine/mod.rs,engine/inner_control.rs}`, `crates/goat2-engine-acp/src/{flavor.rs,agents/antigravity.rs,engine/mod.rs,engine/shared_requests.rs}` | Fail-closed `supports_strict_mcp_session` + `start_strict_mcp_session` enforced natively in `codex`, `claudeAgent`, and `antigravity`. |
| **3. Dream Core, Sandbox, Migration & Host** | `crates/goat2-host-memory/src/memory/dream/{model_rank.rs,model_tier.rs,agentic.rs,agentic_mcp.rs,agentic_mcp_tests.rs,cleanup_migration.rs,claim_gate.rs,l1_plan.rs,recovery.rs,stores.rs,transaction.rs,agentic_tests.rs}`, `crates/goat2-host-memory/src/memory/{commands.rs,service/{policy.rs,dreams.rs,store_ops.rs}}`, `crates/goat2-host-ports/src/control/settings.rs`, `crates/goat2-host-core/src/{core/{host_open.rs,host_services.rs,commands/execute_8_9_14.rs},dev_import.rs,ws/remote_settings.rs,memory/agentic_dream.rs}` | Priority 1-3 + lightweight sub-model resolver; `DreamMemorySandbox` + ephemeral loopback MCP server + cancel-aware runner + `install_dream_bridge`; Phase A/B cleanup migration; startup policy hydration without clobbering on unrelated `UpdateSettings`; CLI/control/remote settings parity. |
| **4. Web UI (`$dev-design`)** | `apps/web/src/settings/memory/{MemoryDreamingBar.tsx,MemoryDreamingBar.test.tsx,MemoryDreamReviewCard.tsx,MemoryScopedView.tsx,memoryPageHelpers.ts}`, `apps/web/src/settings/MemorySettingsPage.tsx`, `apps/web/src/host/{memory.ts,memoryReview.ts,fakeMemory.ts,fake-host/commands-start.ts}`, `apps/web/src/i18n/translations/*/settings.memory.json` (9 locales) | Top-of-Memory-tab `MemoryDreamingBar` with exact `ModelChip`, `Auto | Local` controls, localized fallback reasons, multi-file L1 review card, remote scope picker, Light + Dark Playwright screenshots. |

## Independent Review Log (Neon × Neon)

- **Round 1 (`a022bab5e10`):** `FAIL (3 P0, 6 P1)` — real driver MCP sandboxing & approval handling, cross-file relocation Phase A/B safety, cleanup-migration L1 approval & multi-file L1 UI, localized fallback reasons, cancel/shutdown cleanup, unwired seams (`dev_import`, `control/settings`, remote view), migration monotonicity & startup policy hydration. All fixed in `4001156672b` and merged with `origin/goat2` (`2b2d7e5aa51`) in `b3822edca28`.
- **Round 2 (`b3822edca28`):** `FAIL (0 P0, 2 P1)` — all 3 P0s, P1-1..P1-4, and PR #5494 merge verified clean; flagged `parse_human_cli_value("memoryDreamModel")` missing match arm (P1-A) and unconditional `next_dream_model` sync on unrelated `UpdateSettings` (P1-B), plus Codex dotted user MCP server key fail-closed note (P2). All fixed with regression tests in `f9eb88e07e6`.
- **Final Verification (`f9eb88e07e6`):** **`VERDICT: PASS (0 P0, 0 P1)`**.

## Verification Log (Merged & Final HEAD)

- `scripts/disk-preflight.sh` -> PASS (`315 GB free`, `kache 2.4.0` ok)
- `cargo fmt --all -- --check` -> PASS
- `cargo clippy -p goat2-contracts -p goat2-engine-api -p goat2-engine-codex -p goat2-engine-claude -p goat2-engine-acp -p goat2-host-memory -p goat2-host-ports -p goat2-host-core --all-targets -- -D warnings` -> PASS (0 warnings)
- `cargo test -p goat2-contracts --test generated --test memory_contract --test roundtrip` -> PASS (`generated` 6/6, `memory_contract` 9/9, `roundtrip` 45/45)
- `cargo test -p goat2-engine-codex --lib strict_mcp_approval_tests` -> PASS (1/1)
- `cargo test -p goat2-engine-claude --lib strict_mcp_launch_tests` -> PASS (1/1)
- `cargo test -p goat2-host-memory --lib dream` -> PASS (117/117, including pressure race tests, legacy cleanup migration idempotency + revert, Phase A/B relocation, and agentic store audit)
- `cargo test -p goat2-host-ports --lib control::settings` -> PASS (4/4, including `parse_human_cli_value_handles_memory_dream_model`)
- `cargo test -p goat2-host-core --lib agentic_dream && cargo test -p goat2-host-core --lib dream_tier_wiring_tests` -> PASS (3/3, including `unrelated_update_settings_does_not_clobber_hydrated_deterministic_dream_policy`)
- `pnpm -r typecheck` -> PASS (all workspace packages)
- `pnpm --filter @goat2/web exec vitest run src/settings/memory/MemoryDreamingBar.test.tsx src/settings/memory/MemoryConfigureTab.test.tsx src/host/memory.test.ts` -> PASS
- `pnpm --filter @goat2/client exec vitest run src/settings.test.ts src/memoryFeed.test.ts` -> PASS
- `pnpm check:i18n` -> PASS (9 locales, 0 missing, 0 hardcoded)
- `pnpm check:ratchets` -> PASS (`rust-file-lines-over-1000: 134/134`, `react-compiler-bailouts: 0/0`, `host-core-src-lines: 119785/119810`, 0 unwired seams)
- `python3 scripts/check-layers.py --manifests` -> PASS (59 crates, 0 violations)
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (`discipline: 0 finding(s)`)
- Cleanroom grep (`crates/ packages/ apps/`) -> 0 hits; `.dSYM` count -> 0
- Visual proof: Light + Dark Playwright screenshots of `MemorySettingsPage` with top-of-page `MemoryDreamingBar` & `ModelChip` inspected and uploaded to the PR description (not committed to git).

### NOT RUN
- Live external cloud LLM API dreaming turn against real `codex`/`claudeAgent`/`antigravity` endpoints (covered by real driver strict-MCP unit tests + deterministic fake `EngineFactory` + real loopback `rmcp` MCP server + permission firewall host integration test).
- `apps/mobile` iOS Simulator boot (0 runtime edits under `apps/mobile/`; typechecked cleanly via `pnpm -r typecheck`).

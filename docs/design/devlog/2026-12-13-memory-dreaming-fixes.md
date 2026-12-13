# 2026-12-13 — Memory Dreaming Fixes (6 Observed Bugs & UX Gaps)

- **Branch:** `goat/b1329b07`
- **Base SHA:** `6deac2c68d` (`origin/goat2`)
- **Work Class:** C4 (provider egress consent defaults, ACP strict-MCP sandbox tool matching, transactional memory consolidation / claim-gate partial patch mode, L1 junk filtering, Web UI & remote sync toggle)
- **Constraints:** `crates/goat2-host-core/src/` net prod lines `<= 0`; web first-frame entry bundle `< 2,960,000 B` gzip; `apps/web/src/settings/MemorySettingsPage.tsx` `<= 1000` lines; `merge=false`, 0 `ci:*` labels on Ready PR.

## Phase P — Root-Cause Analysis & Concrete Plan

### 1. Connected Providers Authorized for Dreaming by Default (Opt-Out Model)
- **Root cause:** `DreamModelConsentConfig::default()` initializes `authorized_providers` empty (fail-closed opt-in), causing `pinned_provider_egress_not_authorized` / `no_authorized_memory_egress_provider` until the person visits Configure and enables each provider.
- **Fix:**
  - `crates/goat2-host-memory/src/memory/dream/model_tier.rs`: Add `revoked_providers: BTreeSet<String>` (`#[serde(default, skip_serializing_if = "BTreeSet::is_empty")]`) to `DreamModelConsentConfig`.
    - `is_provider_authorized(id)`: reject empty IDs; return `false` if `revoked_providers.contains(id)`; if `revoked_providers.contains("*")` return `authorized_providers.contains(id)`; otherwise return `true` (connected/authenticated/ready/sandboxed checks remain enforced by `resolve_dream_model`, `resolve_agentic_dream_model`, and `extract/llm.rs`).
    - `grant_provider_egress(id)`: remove `id` from `revoked_providers`, insert into `authorized_providers`.
    - `revoke_provider_egress(id)`: remove `id` from `authorized_providers`, insert into `revoked_providers`.
    - `set_authorized_providers(list)`: parse `"!<id>"` tokens into `revoked_providers` (including `"!*"` -> `"*"`), positive tokens into `authorized_providers` (explicit opt-out `"!<id>"` wins on conflict). Zero wire-schema churn, zero prod lines added to `crates/goat2-host-core/src/`, person-only settings gate preserved verbatim.
  - `apps/web/src/settings/memory/MemoryDreamProviderConsent.tsx`: Show connected/ready providers ON by default unless opted out via `"!<id>"` (or `"!*"` without `"<id>"`). Toggling OFF writes `"!<id>"` into `memoryDreamAuthorizedProviders`; toggling ON removes `"!<id>"`. Update localized copy across all 9 locales.

### 2. Fix `antigravity/claude-sonnet-5-5` Agentic Dreaming & 1-Turn Semantic Fallback
- **Root causes:**
  1. `crates/goat2-engine-acp/src/mcp_tool.rs` matches qualified GOAT MCP titles (`Run mcp_goat_<tool>?`, `default_api:mcp_goat_<tool>`) only against `GOAT_MCP_TOOL_NAMES`, which includes `memory_read`/`memory_search`/`memory_edit` but omits `memory_list`! So Antigravity's first `memory_list` permission request returned `Resolution::Ordinary` and was refused by `strict_mcp_step` in `shared_requests.rs`.
  2. `crates/goat2-engine-acp/src/engine/factory_handshake.rs:245` appended the shell `acp-mcp-call` fallback instruction even when `strict_mcp_only_tools.is_some()`.
  3. `crates/goat2-host-memory/src/memory/dream/agentic_mcp.rs` `matches_allowed_dream_tool_name` / `is_single_allowed_tool_text` missed Antigravity's `mcp_goat_<tool>`, `default_api:mcp_goat_<tool>`, and `Run mcp_goat_<tool>?` formats.
  4. `crates/goat2-engine-acp/src/text_generation.rs` dropped `request.output_schema`, `extract_json_object` broke when preamble prose contained `{...}` before a fenced JSON block, `build_dream_semantic_prompt` omitted the exact JSON schema keys (`files[].proposed_content`), and `run_semantic_consolidation_with_factory` failed with `semantic_output_schema_mismatch` on harmless alias keys (`proposedContent`/`content`) or extra commentary fields.
- **Fix:**
  - Thread `strict_mcp_only_tools` allowlist into `approval_identity` / `mcp_tool` matching ONLY during strict MCP sessions (100% fail-closed outside strict MCP), update `shared_rpc.rs` + `shared_requests.rs`, and suppress `with_acp_tool_fallback` in strict MCP sessions.
  - Update `matches_allowed_dream_tool_name` / `is_single_allowed_tool_text` for Antigravity formats while rejecting compound/non-memory tools.
  - Include exact JSON output schema in `build_dream_semantic_prompt` and `goat2-engine-acp/src/text_generation.rs`; harden `extract_json_object` (fenced JSON blocks first, then valid JSON object scan); normalize canonical `files` array (`proposed_content` / `proposedContent` / `content`) before schema validation in `run_semantic_consolidation_with_factory`.

### 3. Partial Patch Mode for `memory_edit` (Live `dream-0f28f626` Root Cause)
- **Root cause:** `memory_edit` only accepted full-file `content`, forcing models editing large files (e.g., 17 KB `projects/*.md`) to regenerate 6.3k output tokens over 125s and causing accidental `SilentCurrentDrop` rejections.
- **Fix:**
  - `crates/goat2-host-memory/src/memory/dream/agentic.rs` & `agentic_mcp.rs`: Extend `memory_edit` with partial patch parameters (`append_current?: string[]`, `edits?: [{old_text, new_text}]`, `move_to_history?: [{old_text, history_entry?, replacement?}]`), mutually exclusive with full-file `content` (which remains supported for new files & short L1 pages).
  - Apply partial patches cleanly on the current overlay/disk snapshot (rejecting missing or ambiguous `old_text`, forbidding `move_to_history` inside `## History`, creating `# Title\n\n## Current` when appending to a new file), then validate through the exact same `propose_edit_inner` safety pipeline (secrets, `MemoryTrustGate`, tombstones, `AntiWipeoutGuard`, claim-level diff gate, L1/page caps).
  - Update `build_agentic_dream_system_prompt` and `build_agentic_dream_turn_prompt` in `agentic_telemetry.rs` to instruct using partial patch mode by default on existing files.

### 4. Block Junk L1 `MEMORY.md` Proposals in Tier 0 / Fallback Extraction
- **Root cause:** `is_operating_rule_fact` lacked assistant progress-report, numbered-fragment, unbalanced-markdown, and Korean colloquial chat filters (`ㅇㅇ ... 파견해라 앞으로 남은것들` bypassed via `앞으로`); `extract.rs` escaped `<topic>` to `&lt;topic&gt;` without safe decoding on L1 promotion; `plan_l1_consolidation` didn't check `## History` or strip duplicate leading date tags or re-filter carried-over `existing_pending_l1` bullets.
- **Fix:**
  - Enforce `src:user` strictly for all L1 promotion (and verify `src:assistant` never enters L1).
  - Add `decode_safe_html_entities` (decodes `&amp;`, `&quot;`, `&#39;`, and benign `<...>` placeholders while keeping HTML comments and every framing/role tag neutralized).
  - Add `is_unsuitable_for_rules_l1` / strengthen `is_low_signal_markdown_fragment` & colloquial chat filter to reject numbered progress-report fragments (`3. goat2-host-core** ...`), unbalanced `**`, assistant progress narration, and Korean jamo/chat imperatives (`ㅇㅇ`, `ㅋㅋ`, `파견해라`, etc.).
  - Deduplicate incoming L1 candidates against both live bullets and `## History`, strip duplicate `[YYYY-MM-DD]` prefixes, decode entities before canonical dedup, and re-filter carried-over `existing_pending_l1` dream-added bullets.

### 5. Honest `MemoryDreamingBar` Status + Live Active Stage Progress + `Dream now` Feedback
- **Root cause:** `store_ops.rs` dropped `last_completed.fallback_reason` (and `Failed` reports) when config resolved to Agentic; `MemoryDreamingBar` showed a green `● Agentic` dot anyway, left `Dream now` enabled when `dreamStage !== null`, lacked a spinner + localized stage label (`Consolidating with codex/gpt-6-luna…`), and `handleDreamNow` sent errors only to Configure's `syncActionError`.
- **Fix:**
  - `crates/goat2-host-memory/src/memory/service/store_ops.rs`: Surface `last_report` (`Completed` or `Failed`) fallback/failure reason into `dream_fallback_reason` (when prospective resolution had none) and `"failed"` into `dream_last_run_tier` on failure.
  - `apps/web/src/settings/memory/MemoryDreamingBar.tsx` + `memoryStyles.css` + `MemorySettingsPage.tsx` + all 9 `settings.memory.json`:
    - Active stage (`dreaming || detail.dreamStage !== null`): show SVG spinner + localized stage label (`Collecting…`, `Consolidating with {model}…`, `Verifying…`, `Saving…`), disable `Dream now`, show `Cancel`.
    - Fallback/Failed last run: show honest amber `Fallback` / red `Failed` badge + localized reason (never misleading green `● Agentic`).
    - Immediate completion/fallback/error feedback directly in `MemoryDreamingBar` after `Dream now`, plus `dreamReview.reload()`.

### 6. Bonus Check — Remote Machine Memory Sync Toggle Visibility
- **Root cause:** When a remote paired peer has `memorySyncEnabled: false`, `MemorySyncPanel` shows `"Remote machine has Memory Sync disabled"` with no quick action to enable it.
- **Fix:** Expose a 1-click `"Enable sync"` button on disabled remote peer rows in `MemorySyncPanel` (for online remote machines matched by `nodeId` from `useSettingsMachineScope`), dispatching the person-only `update_settings { machine: remote.ref, memorySyncEnabled: true }` command followed by sync refresh, plus a clear disabled-sync banner hint on scoped remote Configure view.

## Phase A — Dual A-Gate Audit & Plan Refinements

### Reviewer 2 (`codex / anthropic/claude-opus-5-5`) Verdict: BLOCKED -> All 6 P1s Resolved in Revised Plan
1. **P1-1 (Legacy consent upgrade safety):**
   - Bump `MODEL_POLICY_SCHEMA_VERSION` from `1` to `2`.
   - Missing/empty `.dream/model_policy.json` -> v2 default-ON (`revoked_providers: {}`).
   - Existing v1 `model_policy.json` with empty `authorized_providers` (e.g. written by `set_policy` when picking a model) -> migrate to v2 default-ON (`revoked_providers: {}`); existing v1 with non-empty `authorized_providers` -> migrate to v2 allowlist (`revoked_providers: {"*"}` + existing grants) so no user silently starts sending memory to previously unauthorized providers.
   - `set_authorized_providers` replaces both `authorized_providers` and `revoked_providers` and stamps `version = 2`: `[]` -> default-ON; list with `"!..."` tokens -> opt-out/explicit rules (`"!<id>"` wins on conflict); positive-only non-empty list -> legacy allowlist (`revoked_providers: {"*"}` + those IDs).
   - `MemoryDreamProviderConsent.tsx` mirrors the exact same semantics (preserving allowlist mode with `"!*"` for legacy positive-only lists so turning off the last provider writes `["!*"]` and never flips to default-ON `[]`).
2. **P1-2 (Settings parser parity across WS/CLI/Control/MCP):**
   - Add `goat2_contracts::settings::dream_authorized_providers::clean` accepting `<id>`, `!<id>`, and `!*`, and wire it into both `goat2-host-ports/src/control/settings.rs` (`parse_dream_authorized_providers`) and `goat2-host-core/src/core/commands/execute_8_9_14.rs` (replacing the 9-line inline loop, reducing `goat2-host-core/src/` prod lines!).
3. **P1-3 (Antigravity `text_generation` tool isolation):**
   - Apply `strict_mcp_disabled_tools()` in `crates/goat2-engine-acp/src/engine/factory_handshake.rs:262` when `self.strict_mcp_only_tools.is_some() || self.text_generation`.
4. **P1-4 (Partial patch `memory_edit` secret/redacted line safety & L1 behavior):**
   - Refuse any `old_text` in `edits` or `move_to_history` that overlaps a line failing `scan_for_secrets_and_pii` (no guess-the-secret oracle).
   - Scan only newly added/changed lines (multiset diff against `base_content`) in `propose_edit_inner` and `claim_gate` (preserving full-file scan for new files) so partial patches on files with pre-existing redacted lines succeed without weakening secret rejection on any new content.
   - Make `content` optional in `memory_edit` schema (`"required": ["path"]`, flat optional properties, no `oneOf`), enforce mutual exclusion on server.
   - `append_current` on `USER.md`/`MEMORY.md` appends L1 bullets before `## History` without adding `## Current`, and skips bullets already present in Current or History by canonical dedup key.
5. **P1-5 (Allowlist single-pass HTML entity decoding):**
   - Single-pass `decode_safe_html_entities`: decodes `&amp;`, `&quot;`, `&#39;`/`&apos;`, and `&lt;X&gt;` ONLY when `X` matches `^[a-z][a-z0-9_-]{0,23}$` and is not a reserved framing/role tag (`system`, `developer`, `assistant`, `user`, `instructions`, `tool_call`, `function_calls`, `goat_memory`, `recalled_memories`, `runtime_info`, `memory_consolidation_data`, `episodic_batch`, `goat_capability_update`). Never decodes `/`, `!`, `?`, `|`, spaces, or attributes; single pass ensures `&amp;lt;` stays literal. Final L1 content validated via `MemoryTrustGate::validate_edit`.
6. **P1-6 (Re-filter carried-over `existing_pending_l1` even on matching `base_sha256`):**
   - Always seed `plan_l1_consolidation` from `base_content`, extracting dream-added candidate bullets from `existing_pending_l1` through the updated filters; if zero clean candidates survive, drop the stale pending proposal.
- **P2s adopted:** Whole-text JSON parse first before fenced-block scan in `extract_json_object`; reject conflicting `content` vs `proposed_content` aliases; never show red "Failed" badge on user-cancelled runs; extract `useMemoryDreamActions` hook so `MemorySettingsPage.tsx` stays well under 1000 lines; hide peer `"Enable sync"` when `nodeId` is missing, peer is offline, or peer is not specifically `remoteDisabled`.

### Reviewer 1 (`antigravity / gemini-4-neon`) Verdict: BLOCKED -> All 3 Remaining P1s Resolved
- **P1-A (Stage 2/3 vs Stage 4 secret-scan parity):** Keep full-file `scan_for_secrets_and_pii` in `propose_edit_inner` and `claim_gate` (matching `MemoryStore::write_file_v2`). Pre-check `base_content` before evaluating `old_text` in partial patch mode and return a fixed non-oracle error when pre-existing sensitive content is on disk.
- **P1-B (Stale `MEMORY.md` pending L1 pruning on disk):** Look up the `MEMORY.md` entry specifically from `pending_l1_approvals()`, and in `transaction.rs` when `prior_pending_run_id.is_some()` and 0 `MEMORY.md` candidates survive, lock pending L1, verify `run_id`, drop only that stale `MEMORY.md` entry (preserving valid `USER.md`), and call `write_pending_l1_approvals(&remaining, ...)`.
- **P1-C (Peer `"Enable sync"` targeting):** Always dispatch peer `"Enable sync"` through home `hostCtx.client` (never `RemoteMemoryClient`), passing `machine: target.ref` only when `!target.isLocal`.
- **All Dual A-Gate P0/P1 blockers resolved; entering Phase B.**

## Phase B & Local Verification Gates (2026-12-13)
- Implemented all 6 scoped fixes across Rust (`goat2-contracts`, `goat2-host-ports`, `goat2-engine-acp`, `goat2-host-memory`, `goat2-host-core`) and Web (`apps/web/src/settings/MemorySettingsPage.tsx`, `apps/web/src/settings/memory/*`, and all 9 locales `apps/web/src/i18n/translations/*/settings.memory.json`).
- **Verification runs (local):**
  - `TMPDIR=/tmp RUST_TEST_THREADS=4 cargo test -p goat2-contracts -p goat2-host-ports -p goat2-host-memory --lib`: `goat2-contracts` 160/160 passed, `goat2-host-ports` passed, `goat2-host-memory` 306/308 passed (`2` unrelated `live_watcher` FSEvents tests timed out in macOS Seatbelt sandbox).
  - `cargo test -p goat2-engine-acp --lib -- --skip timeout_kills_grandchild_process_group`: 709/709 passed (skipped unrelated `timeout_kills_grandchild_process_group` test).
  - `cargo test -p goat2-host-core --lib host_services`: passed.
  - `cargo fmt --check`: passed.
  - `cargo clippy -p goat2-contracts -p goat2-host-ports -p goat2-engine-acp -p goat2-host-memory -p goat2-host-core --all-targets -- -D warnings`: passed (0 warnings).
  - `pnpm --filter @goat2/web exec vitest run --project unit src/settings/memory/`: 20/20 files, 124/124 tests passed.
  - `pnpm check:i18n`: 9 languages, 10,592 keys, 0 missing, 0 problems, 0 hard-coded UI text.
  - `pnpm check:ratchets`: passed (0 regressions; `non-null-assertions` 0/0, `file-lines-over-1000` 0/0).
  - `pnpm check:frontend`: passed (0 layer violations).
  - `python3 scripts/check-layers.py --manifests`: passed (65 crates, 0 violations).
  - `pnpm lint:oxlint apps/web/src/settings/MemorySettingsPage.tsx apps/web/src/settings/memory/`: passed (0 errors, 0 warnings).
  - `pnpm typecheck`: passed across all 22 workspace projects.
  - `pnpm --filter @goat2/web build`: built cleanly; entry bundle gzip `1,413,158 B` (`< 2,960,000 B`).
  - `crates/goat2-host-core/src/` net diff: `-7` production lines (`-5` total lines); `MemorySettingsPage.tsx`: `993` lines (`<= 1000`); `.dSYM` count: `0`.
  - `NOT RUN:` Full `cargo test --workspace` and live Electron/Tauri host run; CI PR Fast Gate will verify the pushed PR head.

## Phase C — Dual C-Gate Code Review (2026-12-13)
- **Round 1 (`e6eb81ce85`):**
  - Reviewer 1 (`antigravity / gemini-4-neon`, `thought_level: high`): `BLOCKED` on 1 P1 (`transaction.rs:1730-1738` deleting an existing valid `MEMORY.md` pending approval if Stage 4 emptied `surviving`).
  - Fixed in `0a4054db74`: removed the inner empty-`surviving` deletion branch, merged untouched pending paths on `!surviving.is_empty()`, added `c_gate_p1_stage4_rejection_on_user_md_preserves_existing_valid_memory_md_pending_approval`, updated `store_ops.rs:231` and stale `goat2-host-ports` schema descriptions.
- **Round 2 (`0a4054db74` -> `77db01464f`):**
  - Both Reviewer 1 (`antigravity / gemini-4-neon`) and Reviewer 2 (`codex / anthropic/claude-opus-5-5`, `reasoningEffort: high`) identified the exact same residual P1 (`transaction.rs:1746`: outer `else if` could still delete a valid prior `MEMORY.md` pending approval when Stage 3 concurrent edit or Stage 4 archive-dep check emptied `pending_l1_list`), with zero other P0/P1 findings across all 44 files.
  - Fixed in `77db01464f`: tracked explicit `prior_memory_pending_pruned` at the Stage 2 -> Stage 3 boundary (`executed_mode != "agentic" && prior_pending_run_id.is_some() && !skipped_paths_pre.contains("MEMORY.md") && pending_l1_list.iter().all(...)`) + `!skipped_paths.contains("MEMORY.md")`, and added `c_gate_r2_p1_stage3_concurrent_edit_preserves_existing_valid_memory_md_pending_approval`.
  - Re-verified: `308/308` `goat2-host-memory` tests (`--skip live_watcher`), `cargo clippy -p goat2-host-memory --all-targets -- -D warnings`, `node scripts/check-discipline.ts origin/goat2 HEAD` (`0 findings`).
- **Final Verdicts (`77db01464f`):**
  - Reviewer 1 (`antigravity / gemini-4-neon`): **APPROVED** (`thr_f469dd58e0d6660a26293a4e3ba2aabb`).
  - Reviewer 2 (`codex / anthropic/claude-opus-5-5`): **APPROVED** (`thr_f25227a2a3a47b038b6d1381f1087a76`, confirming `77db01464f` resolved the pending-approval pruning issue; final sign-off `thr_fc516a91fb1d9571be27e9698973aa78`).
- **UI Screenshots:** Captured and visually verified Light & Dark screenshots of `Settings > Memory & Storage > Configure` (`MemoryDreamingBar` + default-ON `Provider access` toggles) via Playwright against `apps/web/dist`.
- **PR #5933 Fast CI Gate Fix:**
  - Addressed the residual non-additive pending `MEMORY.md` carry-over case in `l1_plan.rs` (only re-filtering from `base_content` when the prior pending proposal is purely additive; preserving `seed_content = existing.proposed_content` for removals/condensations, verified by `c_gate_opus_p1_deterministic_dream_preserves_pending_memory_md_that_removes_or_condenses_lines`).
  - Split `agentic.rs` (`-> agentic_patch.rs`), `agentic_mcp.rs` (`-> agentic_mcp_policy.rs`), and `agentic_tests.rs` (`-> agentic_fixes_tests.rs`) so all 6 files stay `< 975` lines (`rust-file-lines-over-1000: 132 / 134`).

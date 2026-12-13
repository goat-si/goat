# Memory Sync Defaults, Agentic Dreaming Reliability, Stale L1 Cleanup, and Stage 1 LLM Extraction

- **Date:** 2026-12-13
- **Base SHA:** `d5b26248ca886d6e22872bad319aa81edcd26488`
- **Class:** C4 (public `HostSettings` default + schema regeneration, `/mesh/memory` HTTP refusal semantics, persisted `.dream/cursor.json` / `.history/runs.jsonl` / `.dream/pending_l1_approval.json` state, and Stage 1 LLM extraction routing)
- **Delivery:** 1 cohesive PR against `goat2` (4 scoped commits, 0 `ci:*` labels; merge deferred to release cut)

## Problem Summary & Root Causes

1. **Personal Pen Mesh `memory_sync_enabled` defaults to `false` and reports generic dial refusal:**
   - `crates/goat2-contracts/src/settings.rs` defaults `HostSettings::memory_sync_enabled` to `false` (both `Default` and `FileSettings`), so remote peers reject `/mesh/memory` with HTTP 403 (`crates/goat2-host-ws/src/ws/peer/mod.rs:240`).
   - `crates/goat2-host-mesh/src/pen_links/card_source.rs:339` maps all WebSocket handshake failures to `LinkError::Refused` (`"the remote refused the connection"`), hiding the distinction between a disabled remote sync setting and transport refusal.
2. **Agentic Dreaming 0-edit black box and silent episodic consumption:**
   - `crates/goat2-host-memory/src/memory/dream/agentic_mcp.rs:425` (`matches_allowed_dream_tool_name`) rejects bare `memory_*` tool names while `is_allowed_dream_permission_request` still allowed `ProviderRequestKind::Command`.
   - `crates/goat2-host-memory/src/memory/dream/claim_gate.rs:376-498` over-rejects legitimate Agentic Dreaming operations: moving date-tagged `## Current` bullets to `## History` fails `SilentCurrentDrop` because `old_claim.text` keeps its `[YYYY-MM-DD]` tag while `strip_history_claim_wrappers` strips it; enriching/deduplicating/synthesizing topic bullets fails `TopicContentDeleted` line-for-line survival; cross-file relocations are only enabled during `cleanup_migration_mode`.
   - `crates/goat2-host-memory/src/memory/dream/agentic.rs:880-904` uses defensive zero-edit-friendly prompt framing, and `agentic_mcp.rs:840` leaves `summary: None` and omits tool-call/rejection telemetry.
   - `crates/goat2-host-memory/src/memory/service/dreams.rs:109` skips writing `.history/runs.jsonl` whenever `file_changes.is_empty()`.
   - `crates/goat2-host-memory/src/memory/dream/transaction.rs:1509` marks every scanned episodic entry as consumed even when `staged_edits == 0` alongside tool rejections, permission denials, or errors.
3. **Stale `pending_l1_approval.json` lingers indefinitely:**
   - `crates/goat2-host-memory/src/memory/dream/recovery.rs` checks `base_sha256` only when the user clicks Approve, never expiring stale proposals on host startup or at Dreaming start.
4. **Stage 1 extraction (`extract.rs`) is regex-only:**
   - `crates/goat2-host-memory/src/memory/extract.rs` splits turns with regex heuristics instead of structured LLM extraction with warm-cache session-model preference, shared lightweight fallback chain, and deterministic offline fallback.

## Plan

### 1. Personal Pen Mesh `memory_sync_enabled` Default ON + Clear Disabled Error
- Flip `memory_sync_enabled` default to `true` in `crates/goat2-contracts/src/settings.rs` (`HostSettings`, `Default`, `FileSettings`), keeping `unreadable_defaults()` in `crates/goat2-host-kit/src/settings.rs` fail-closed (`false`). Unmodified settings files omitting `"memorySyncEnabled"` pick up `true`; explicit `"memorySyncEnabled": false` stays `false`.
- Regenerate `packages/contracts-rs` via `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` and update contract fixtures, `packages/goat2-client/src/settings.ts`, `apps/web/src/settings/memory/MemoryScopedView.tsx`, `apps/web/src/onboarding/WelcomePreferences.tsx`, `apps/web/src/host/fake-host/helpers.ts`, and affected tests.
- In `crates/goat2-host-ws/src/ws/peer/mod.rs:upgrade_memory`: after `peer_may(MemorySync)` succeeds, return `403 Forbidden` with header `x-goat2-memory-sync-reason: disabled` and body `"memory_sync_disabled"` when `!memory.is_sync_enabled()`. Keep unauthorized `!peer_may` as plain `403 Forbidden` without leaking sync state.
- In `crates/goat2-host-mesh/src/pen_links/{card_source.rs, usage.rs}`: add `dial_memory_path` returning `MemorySyncDialError::{RemoteDisabled, Forbidden, Transport(LinkError)}`:
  - Explicit `x-goat2-memory-sync-reason: disabled` (or body `"memory_sync_disabled"`) -> `RemoteDisabled` -> record `MemorySyncPeerState::Disabled` with `"Remote machine has Memory Sync disabled"`.
  - Plain `403` without `disabled` reason header -> `Forbidden` -> record `MemorySyncPeerState::Error` with `"Remote machine refused Memory Sync (HTTP 403 — check Memory Sync setting or device authorization)"` (distinguishing HTTP 403 refusal from transport dial refusal without mislabeling unauthorized/revoked peers as `Disabled`).
  - Transport failures and non-403 HTTP errors stay `memory sync dial failed: {err}` (`MemorySyncPeerState::Error`).
- In `crates/goat2-memory/src/sync_db/maintenance.rs`: preserve `MemorySyncPeerState::Disabled` instead of overwriting it with `SnapshotRequired` when `peer_snap` is true.
- In `apps/web/src/settings/memory/{memoryViewModel.ts, MemorySyncPanel.tsx}` and all 9 locales (`apps/web/src/i18n/translations/*/settings.memory.json`): localize `"Remote machine has Memory Sync disabled"` cleanly in muted tone (not danger-red, no duplicate text when `peer.state === "disabled"`).

### 2. Agentic Dreaming Reliability, Telemetry, Cursor Protection & Recovery
- **Permission firewall (`agentic_mcp.rs`):** Disallow `ProviderRequestKind::Command` in `is_allowed_dream_permission_request` (accept strictly `Permission | McpElicitation`); allow bare and `goat`-prefixed forms of the 4 sandbox tools (`memory_list`, `memory_read`, `memory_search`, `memory_edit`) with exact token matching.
- **Claim-level diff gate (`claim_gate.rs`, `agentic.rs`, `cleanup_migration.rs`, `transaction.rs`):**
  - Fix date-tagged `## Current` -> `## History` moves (compare both `norm` and `norm_no_date`).
  - Topic-page bullet synthesis & dedup (`claim_gate.rs`): allow ordered-equivalent / provenance-enriched / deduplicated topic-page bullets and tightly-constrained bullet synthesis that MUST satisfy ALL 5 semantic invariants: (1) identical `detect_negative_polarity`, (2) full subset preservation of `extract_numeric_literals`, `extract_operator_tokens`, `extract_exact_case_paths`, `extract_exact_case_urls`, and `extract_backtick_spans`, (3) `>= 80%` content-token coverage of the old bullet, and (4) clause-level preservation (`>= 75%` token coverage per independent clause separated by `;` or `. ` across surviving `## Current` bullets). NEVER relax `## History`, L1 (`USER.md`/`MEMORY.md`), or non-bullet lines (headings, prose, numbered lists).
  - Attached `<!-- fact:... -->` comments (`claim_gate.rs:478-493`): reuse the exact same bullet-accounted-for predicate (including `norm_no_date`, ordered-equivalent, synthesis, History move, relocation, or tombstone) so updating/moving a commented bullet never fails `TopicContentDeleted` on the comment line.
  - Safe cross-file relocations for non-L1 topic pages:
    - Exclude `is_l1` (`MEMORY.md`, `USER.md`) from `collect_cross_file_preserved_claims` so a move into unapproved L1 is never treated as preserved.
    - Decouple `cross_file_preserved_claims` (enabled for non-L1 topic pages in all agentic runs) from `allow_broken_fragments` (strictly `needs_cleanup_migration` only).
    - Pass `allow_broken_fragments: needs_cleanup_migration` in Stage 3 dry-run and Stage 4 Phase B (`transaction.rs`), and keep L1 cross-file relocations restricted to `needs_cleanup_migration` so `approve_pending_l1_inner` always agrees with Stage 3/4.
- **Prompt & runtime telemetry (`agentic.rs`, `agentic_mcp.rs`, `dream/agentic_telemetry.rs`):**
  - Extract helper structs/functions to keep `agentic.rs` and `agentic_mcp.rs` strictly under 1,000 lines (`rust-file-lines-over-1000` ratchet).
  - Update system/turn prompts to actively synthesize, deduplicate, consolidate, and self-correct on `memory_edit` errors; bump `DREAM_AGENTIC_MAX_TURNS` to 12.
  - Capture per-tool counts, bounded scrubbed tool rejection/error reasons, permission denial count, and assistant final summary (`TurnItemBody::AssistantMessage`).
- **Mandatory `.history/runs.jsonl` recording (`service/dreams.rs`):**
  - Record a `Dreaming` run entry for every executed non-dry-run dream where `status != Skipped` (including 0-edit, L1-only, rejected, failed, and deterministic-fallback runs; never log hourly `Skipped` / `auto_gate_not_met` no-ops), with `revertible: !files.is_empty()` and concise secret-scrubbed, jargon-free telemetry summary.
- **Cursor protection & bounded recovery (`transaction.rs`, `stores.rs`):**
  - Do NOT insert scanned entries into `cursor.consumed_entry_ids` when:
    - `staged_edits == 0` in agentic mode AND any tool rejection, permission denial, conflict, error, or premature exit occurred; OR
    - an agentic run failed at runtime and fell back to Tier 0 with zero edits (`file_changes.is_empty() && pending_l1_list.is_empty()`).
  - Add bounded, idempotent one-time recovery (`zero_edit_recovery_version`: `1` in `DreamCursor::default()`, `#[serde(default)]` = `0` on legacy files, merged via `.max(...)` in `commit_cursor_snapshot`, plus `reprocess_recent_episodic`): requeue up to 50 recent (last 7 days) consumed entries whose `observed_date` is strictly after the latest committed file-editing `Dreaming` run's date (or when no committed file-editing `Dreaming` run exists), and reset `last_attempted_sort_key`/`next_eligible_at` when `requeued > 0`.

### 3. Auto-Expire Stale `pending_l1_approval.json`
- Add `expire_stale_pending_l1_approvals` in `crates/goat2-host-memory/src/memory/dream/recovery.rs` comparing each pending item's `base_sha256` against current on-disk SHA-256 of its target L1 file (strictly `"MEMORY.md" | "USER.md"`, validated via `resolve_no_symlinks`), preserving still-fresh items and `cleanup_migration` flag, clearing stale items atomically with `tracing::info!`, and treating `lock_pending_l1()` `MemoryError::Conflict` contention as `Ok(Vec::new())`.
- Invoke synchronously on startup (`MemoryService::open_internal`, before reading `pending_l1_approvals()`), after `Committing` roll-forward in `recover_incomplete_dreams`, and at Dreaming Stage 1 (`run_transactional_dream`, guarded by `if !opts.dry_run`).

### 4. Stage 1 Structured LLM Extraction (`extract/llm.rs`)
- Add optional `session_model: Option<ModelSelection>` and `session_context_tokens: Option<u64>` (`#[serde(default)]`) to `TurnDigest` (`extract.rs`), populated in `crates/goat2-host-core/src/core/actor/finish.rs` from `run.usage` (`last_used_tokens.or(last_input_tokens).unwrap_or(used_tokens)`) while keeping `finish.rs < 1,000` lines and `host-core-src-lines` net delta `<= 0`.
- Add `crates/goat2-host-memory/src/memory/extract/llm.rs` with `EpisodicLlmExtractor` trait and `BridgedEpisodicLlmExtractor<L: DreamFactoryLookup>` installed via unified `install_memory_llm_bridge(&memory, lookup)` (replacing `install_dream_bridge` in `host_services.rs` with 0 net lines) into a shared `Arc<RwLock<Option<Arc<dyn EpisodicLlmExtractor>>>>` slot on `MemoryService` so late installation reaches already-spawned workers.
- Cheap local pre-filter BEFORE any LLM call: check `memory_enabled`, `HumanDirect`, `!is_incognito`, `access_ceiling >= ReadWrite`, strip boilerplate/fenced code dumps, drop empty/pure-chatter/whole-dump turns immediately with 0 LLM calls.
- 3-tier routing (always passing `reasoning_effort: Some("low")` for speed/cost bounds):
  1. **Priority 1 (Session model first):** Turn's `session_model` when ready/startable/chat-capable and `session_context_tokens.unwrap_or(0) <= 100_000` (zero new provider egress).
  2. **Priority 2 (Lightweight fallback chain with egress boundary):** When session-model reuse is unavailable/over-budget or fails at runtime:
     - First try a ready lightweight model on the turn's own provider instance (`session_model.instance_id`, zero new provider egress).
     - Next fall back along the shared lightweight chain (`goat2_host_kit::lightweight_model::pick_auto`: `codex/gpt-6-luna` -> `claudeAgent/claude-haiku-5-5` -> `antigravity/gemini-4-hydrogen` -> lowest-tier lightweight chat model) ONLY across providers authorized by `DreamModelConsentConfig::is_provider_authorized` or the host's configured `text_generation_model_selection` instance.
  3. **Priority 3 (Offline deterministic fallback):** Existing regex `extract_digest_now` when all LLM routes are unavailable, unconsented, or fail.
- Non-blocking bounded concurrency & clean shutdown in `EpisodicExtractor` (`extract.rs`):
  - Bounded concurrent extraction permits (up to 4 in-flight LLM extractions) so slow 20s LLM calls on one thread never head-of-line block other threads, while shard appends stay atomic/serialized.
  - Cancellation flag + `Notify` checked by in-flight LLM calls so `shutdown()` aborts pending LLM calls cleanly within a short bounded grace window (<= 2s) instead of hanging.
- Post-LLM safety & quality invariants: bounded prompt (<= 12k chars), `<`/`>` neutralization inside `<turn_transcript>`, pre-send secret/PII scrubbing, empty scratch `cwd`, 20s timeout, strict JSON Schema (`{ userFacts: string[], assistantDecisions: string[] }`), deterministic Rust `userFacts` speaker-attribution grounding (pre-strip `is_agent_authored_message` & `assistant:`/`model:`/`bot:` lines; empty filtered user text -> force `userFacts = []`; require content-token overlap with filtered user text, demoting assistant-only claims), chatter/numbered-list filtering, secret/PII refusal, `TombstoneIndex::is_suppressed`, 600-char cap, and canonical provenance/backlinks.

## Verification Plan
- RED -> GREEN tests for all 4 defects across `goat2-contracts`, `goat2-host-kit`, `goat2-host-ws`, `goat2-host-mesh`, `goat2-host-memory`, `goat2-host`, `packages/goat2-client`, and `apps/web`.
- Gates: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` on all touched crates, `cargo test` on all touched crates + `goat2-host` integration tests, `pnpm -r typecheck`, `pnpm run check:i18n`, `pnpm run check:ratchets`, `pnpm run check:frontend --changed`, and `node scripts/check-discipline.ts origin/goat2 HEAD`.

## Progress Log
- 2026-12-13: Completed codebase research and drafted plan for A-Gate independent review.
- 2026-12-13: Completed 2-round A-Gate independent plan review and folded all P0/P1 findings (5-invariant topic synthesis, `<!-- fact:... -->` handling, non-L1 cross-file isolation, cross-provider Stage 1 egress consent, bounded concurrency/shutdown, plain 403 vs explicit `x-goat2-memory-sync-reason: disabled`, skipped-run telemetry exclusion, recovery cursor semantics, startup/dreaming stale L1 expiry lock/dry-run/ordering guards, deterministic `userFacts` grounding).
- 2026-12-13: Implemented all 4 fixes end-to-end with RED -> GREEN tests across Rust (`goat2-contracts`, `goat2-memory`, `goat2-host-kit`, `goat2-host-ws`, `goat2-host-mesh`, `goat2-host-memory`, `goat2-host-core`, `goat2-host`) and TypeScript (`packages/contracts-rs`, `packages/goat2-client`, `apps/web` + 9 i18n locales). Verified `pnpm run check:ratchets` (all PASS; `host-core-src-lines` within ceiling, `rust-file-lines-over-1000` 134/134), `pnpm -r typecheck` (PASS), `pnpm run check:i18n` (0 missing), `pnpm run check:frontend --changed origin/goat2` (PASS), and `goat2-host-memory --lib` (294/294 passed).
- 2026-12-13: Ran C-Gate Round 1 independent diff review (Defects 1, 2, 3 clean; 3 P1 findings in Defect 4 `extract/llm.rs`). Folded all 3 P1s (strict consent-only Priority 2b without `text_generation_model_selection` bypass; CJK/Hangul bigram grounding + same-language prompt rule + cross-language fallback; un-fenced PEM private-key & standalone base64 scrubbing), `assistantDecisions` grounding, split `extract/llm_grounding.rs`, updated `crates/goat2-host/tests/memory_tools.rs` default `syncEnabled == true`, and verified `goat2-host-memory --lib` (295/295 passed).

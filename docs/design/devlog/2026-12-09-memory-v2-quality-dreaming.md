# Memory v2 Quality, Dreaming Precision, and Model-Unpinned Consolidation

## Goal

Fix four production quality defects in GOAT 2 Memory v2 while preserving strict safety gates (`require_l1_approval`, `## History` immutability, claim-level diff verification, and fail-closed egress):

1. Stop `USER.md` from accumulating dated/particle near-duplicates and stop colloquial one-off session imperatives from being promoted into L1.
2. Align Dreaming L1 maintenance budgets to actual prompt injection slots (`USER.md` 2,000 / target 1,800 chars; `MEMORY.md` 2,500 / target 2,250 chars) and route all L1 compaction/demotion through transactional staging, verified L2 `## History` archive proofs, and approval gating.
3. Eliminate false-positive `<recalled_memories>` injections on short entity-free meta/chatter turns (including turn 1) and weak pure-semantic episodic hits while preserving positive recall for Korean/English proper nouns, code identifiers, and multi-lane hits.
4. Implement a 3-Tier model-unpinned Dreaming pipeline (`Tier0Deterministic` / `Tier1AutoProvider` / `Tier2PinnedOverride`) that always completes deterministically with zero providers or offline, keeps Tier 1 fail-closed behind explicit persistent egress consent and tool-disabled isolation capability checks, wires the host provider snapshot into `MemoryV2Service`, and enforces durable progress tracking, exponential backoff, and fair round-robin backlog traversal.

## Baseline & Audit Evidence

Baseline commit: `a19890a0fbe65f8c79f84c4393d488291deaccae` (`origin/goat2`, 2026-12-09).

Observed in code before edits (pinned to `a19890a0fbe`):

- **Defect 1 (L1 dated duplicate accumulation & ephemeral imperatives)**:
  - `crates/goat2-host-memory/src/memory/dream.rs:588` normalized bullets without stripping leading `[YYYY-MM-DD]` date tags, so identical facts observed on different dates persisted as separate `USER.md` bullets.
  - `crates/goat2-host-memory/src/memory/dream/maintenance.rs` excluded `USER.md` from maintenance sweeps.
  - `crates/goat2-host-memory/src/memory/extract.rs` and `dream/{candidates,topics,sentences}.rs` lacked a colloquial one-off session command filter.
- **Defect 2 (L1 budget mismatch & transaction bypass)**:
  - `crates/goat2-host-memory/src/memory/dream.rs:87` set `L1_MAX_CHARS = 12_000` (nearly 5x the `MEMORY.md` 2,500-char and `USER.md` 2,000-char prompt slots).
  - `crates/goat2-host-memory/src/memory/dream/transaction.rs:133` called `demote_oversized_l1` directly before staging, bypassing `require_l1_approval` and the claim-level diff gate, and `maintenance.rs` (`prune_and_decay_memory_files`) also called `demote_oversized_l1` directly from the legacy cycle.
- **Defect 3 (`<recalled_memories>` false positives)**:
  - `crates/goat2-host-memory/src/memory/recall.rs` only gated chatter/meta skips when `prior_recall_turns > 0`, allowing turn-1 status/meta queries to trigger recall.
  - `contains_likely_entity` treated generic 2+ character Korean operational words (status/check/build/fix/file/code) as proper entities, bypassing short-query suppression.
  - `crates/goat2-memory/src/search.rs` lacked an episodic pure-semantic cosine floor (`0.50`) and pure-semantic tail margin.
- **Defect 4 (Model-unpinned Dreaming & backlog cursor)**:
  - Dreaming had no structured 3-tier model resolver, explicit egress consent store, or host provider pool wiring.
  - `DreamCursor` lacked durable progress/backoff/fair-traversal state for bounded backlog draining.

Red-first proof before production edits (observed on `a19890a0fbe` + 4 new failing regression tests):

- `cargo test --locked -p goat2-host-memory red_first_` -> **FAIL (0 passed, 4 failed)**:
  - `red_first_user_md_collapses_dated_and_particle_duplicates`: `USER.md` grew from 4 to 5 duplicate bullets.
  - `red_first_ephemeral_session_imperative_does_not_promote_to_l1`: `"내 브랜치 지금 푸시해줘"` promoted into `USER.md`.
  - `red_first_memory_md_over_2500_chars_demotes_safely_with_approval_and_history_archive`: 3,400-char `MEMORY.md` did not trigger demotion or respect `require_l1_approval`.
  - `red_first_meta_and_unrelated_queries_inject_zero_recalled_memories`: 50 short meta/chatter queries produced multiple false-positive `<recalled_memories>` injections.

## Decisions

1. **Strictly ordered lossless equivalence for automatic duplicate omission** (`crates/goat2-host-memory/src/memory/dream/tokens.rs`): Automatic dedup requires identical ordered stemmed tokens plus matching polarity, numeric literals, comparison/assignment/logical operators (`=`, `!=`, `<`, `>=`, prefix `!`), exact-case file paths, exact-case URLs, and exact-case inline code spans. Swapped roles (`A depends on B` vs `B depends on A`), polarity flips, operator flips (`FLAG=1` vs `FLAG!=1`), case-distinct paths, and numeric changes are never merged.
2. **Explicit dream ownership and archive-verified transactional demotion** (`crates/goat2-host-memory/src/memory/dream/{bullets,l1_plan,claim_gate,transaction,maintenance,recovery}.rs`): Plain dated handwritten bullets are never treated as dream-owned; only explicit provenance markers (`<!-- dream:l1 observed:YYYY-MM-DD -->` or `provenance:dream_verified@...`) qualify for automatic demotion. Every L1 omission requires either a tombstone, an ordered-equivalent surviving bullet preserving pins, or a full-block SHA-256 digest-verified L2 `## History` archive proof. Exact L1 survival also verifies pin metadata preservation so stripping `<!-- mem:... pinned ... -->` while keeping bullet text fails the gate. Both transactional and legacy maintenance entrypoints honor `require_l1_approval`. Staging manifests (`StagedFileEntry`) persist `archive_deps` and `archived_demoted_keys` so crash recovery (`recovery.rs`) tracks per-family failures and verifies on-disk L2 archive proofs before allowing any L1 shrink to roll forward.
3. **Fail-closed 3-tier model-unpinned Dreaming** (`crates/goat2-host-memory/src/memory/dream/model_tier.rs`, `crates/goat2-host-core/src/core/host_services.rs`):
   - `Tier0Deterministic` always executes first and guarantees completion with zero providers or offline.
   - `Tier1AutoProvider` (`Auto`) is fail-closed unless `.dream/model_policy.json` explicitly authorizes the provider AND the driver is in the verified tool-disabled `EngineFactory::generate_text` allowlist (`claudeAgent`, `pi`, `omo`, `grok`, `antigravity`, `fx`; drivers with read tools enabled or fail-open MCP discovery such as `codex` stay fail-closed).
   - `HostDreamProviderPool` and `HostDreamSemanticConsolidator` are wired into `MemoryService` inside `Host::start_memory_v2_subsystems`: proposals execute via one-shot `EngineFactory::generate_text` inside a fresh empty RAII scratch `cwd` (never exposing `memory_root`), with strict JSON Schema validation (`dream_semantic_output_schema`), path allowlist, size bounds, secret-redaction checks, staged `<!-- demoted:... -->` archive preservation, and claim-level diff gating against the **Tier 0 staged content** (`tier0_new`) so semantic rewrites cannot drop newly staged episodic facts or demoted archive blocks. Stage 4 additionally verifies that actually committed L2 files carry the SHA-256-verified demoted archive keys before allowing any L1 shrink or pending L1 approval.
4. **Scoped recall precision gates** (`crates/goat2-memory/src/search.rs`, `crates/goat2-host-memory/src/memory/recall.rs`): Turn-1 short entity-free generic/meta queries (`<= 48` chars, `<= 5` terms) skip recall cleanly while preserving 2-character Korean proper nouns and technical identifiers. Pure-semantic episodic hits require cosine `>= 0.50` and drop weak tail hits (`>= 0.12` below top hit and `< 0.55`) without discarding Exact/FTS/Hybrid or strong semantic matches. Recurring durable instructions (`매 PR마다 ...`, `before pushing ...`) are preserved by the ephemeral imperative filter.
5. **Durable backlog progress, safe retention gating, and fair round-robin traversal** (`crates/goat2-host-memory/src/memory/dream/{stores,episodic,transaction}.rs`): Progress counts only strictly consumed unique episodic IDs (`unique_consumed_count > 0`). Fair traversal persists a total-order sortable watermark (`last_attempted_sort_key = "<priority>|<observed_date>|<entry_id>"`) independent of the unconsumed set and tracks complete-sweep stalls (`consecutive_stalled_sweeps`), so a long prefix of failing entries (>1,500) never starves healthy tail entries before halting automatic drain after 3 complete stalled sweeps. Expired episodic shard pruning runs ONLY when zero unconsumed backlog remains (`!has_more_unconsumed`) and zero contradictions were deferred.

## Active Branches/SHAs

| Branch | Scope | Base / Tip SHA (date) |
|---|---|---|
| `goat2_memory_v2_quality_dreaming_model_free` | Defects 1–4 + 3-Tier model-unpinned Dreaming + tests + devlog | base `a19890a0fbe65f8c79f84c4393d488291deaccae` (2026-12-09), tip recorded on commit |

## Verification Proofs

Observed on current working tree (to be re-confirmed on exact committed HEAD):

- `scripts/disk-preflight.sh` -> PASS (840 GB free, kache 2.4.0 healthy)
- `cargo fmt --check` -> PASS (exit 0)
- `cargo test --locked -p goat2-memory` -> PASS (108 passed, 0 failed across 9 test targets)
- `cargo test --locked -p goat2-host-memory` -> PASS (227 passed, 0 failed, including red-first, dedup, operator/case preservation, pin-preservation, digest-verified multiline archive proof, crash-recovery L2 archive conflict guard, semantic Tier-0 preservation, bounded retention safety, full-sweep sortable fair traversal, model-tier, and 50-query recall precision tests)
- `cargo test --locked -p goat2-host-core memory` -> PASS (41 passed, 0 failed, including end-to-end `HostDreamProviderPool` + `HostDreamSemanticConsolidator` fail-closed default / `codex` fail-closed / authorized `claudeAgent` Tier 1 in empty temp `cwd` / fallback-to-Tier-0 test)
- `cargo clippy --all-targets --locked -p goat2-memory -p goat2-host-memory -p goat2-host-core -- -D warnings` -> PASS (0 warnings)
- `pnpm check:ratchets` -> PASS (0 regressions; `host-core-src-lines`: `170259 / 170313`, `rust-file-lines-over-1000`: `230 / 230`)

`NOT RUN:`
- Full workspace `cargo test --workspace` (targeted memory + host-memory + host-core memory suites ran locally; full cross-platform CI runs on PR).
- Live network invocation against an external LLM endpoint for Tier 1 (wired end-to-end through `EngineFactory::generate_text` and verified with a fake `EngineFactory` in `goat2-host-core`).
- Live ONNX embedding model download / GPU runtime benchmarks.
- UI / Playwright / mobile simulator tests (no UI or `apps/` code touched).

## Open Gaps

1. **Settings UI toggle for `.dream/model_policy.json` (P2, follow-up)**: `DreamModelConsentStore`, `HostDreamProviderPool`, and `HostDreamSemanticConsolidator` are wired end-to-end and fail-closed by default; exposing provider egress authorization and `DreamModelPolicy` selection in Settings UI can follow in a dedicated UI slice.
2. **Bot-scoped `MEMORY.md` budget demotion tuning (P3, follow-up)**: Current L1 demotion handles shared `USER.md` (2,000/1,800) and `MEMORY.md` (2,500/2,250); extending per-bot `bots/<id>/MEMORY.md` (2,000/1,800) budget enforcement into bot-scoped Dreaming runs can follow cleanly using the same `plan_l1_consolidation` helper.

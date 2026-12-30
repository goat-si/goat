# Host Ports, Host API, and Memory Rust Monolith Splits

## Goal

Decompose 4 production Rust monoliths exceeding 1,000 lines (6,510 total lines) into cohesive
submodules (every file <= 1,000 lines) while preserving 100% of external/internal exports,
security/redaction invariants, MCP strict validation, memory privacy/taxonomy determinism, and
3-tier dreaming consent/isolation rules, clearing 4 files from `rust-file-lines-over-1000` with
zero edits outside the 4 target modules and this devlog.

## Baseline & Audit Evidence

- Baseline commit: `4bc33b8c` (`origin/goat2`, 2026-12-29).
- Monolith baseline line counts (observed now via `wc -l`):
  - `crates/goat2-host-ports/src/core/handoff.rs`: 1,650 lines
  - `crates/goat2-host-api/src/api/mcp_args.rs`: 1,650 lines
  - `crates/goat2-memory/src/taxonomy.rs`: 1,641 lines
  - `crates/goat2-host-memory/src/memory/dream/model_tier.rs`: 1,569 lines
- Allowlist audit (observed now via `rg` across `scripts/`): none of the 4 files are pinned by exact
  filename in `scripts/lib/ratchets.ts`, `scripts/lib/os-side-effect-allowlist.ts`, or other
  allowlists. All `// discipline-allow: suppression-reason ...` and `#[allow(...)]` reason comments
  were preserved in place on moved items.
- Intra-module duplication identified (inferred from reading code):
  1. `core/handoff.rs`: duplicated `HandoffStrategy::CheckpointSummary` branch across
     `prepare_provider_handoff_with_secrets` and `prepare_provider_handoff_with_budget`; duplicated
     `TurnItem` / `TurnItemBody::Handoff` construction across `pending_handoff_item` and
     `completed_handoff_item`; duplicated omitted-ID tail-trimming loop and omitted-ID note
     formatting across `select_and_render` and `selection_footer`.
  2. `api/mcp_args.rs`: identical manual `Deserialize` boilerplate extracting required
     `clientRequestId` across `ProjectCreateArgs` and `ProjectUpdateArgs`.
  3. `taxonomy.rs`: repeated left-token-boundary checks across 4 call sites; repeated short-acronym
     guard across `english_entity` and `name_phrases`; repeated `## History` heading and
     `<!-- mem:` comment detection across `find_block_by_key` and `archive_resolved_tasks`.
  4. `dream/model_tier.rs`: duplicated 5-step fail-closed pinned-candidate validation and 3-stage
     fail-closed candidate filtering (`authenticated && ready` -> capability -> egress consent)
     across `resolve_dream_model` and `resolve_agentic_dream_model` / `auto_agentic`.

## Decisions

1. **Cohesive submodule layouts with 100% re-export parity (lane, 2026-12-29)**:
   - `crates/goat2-host-ports/src/core/handoff.rs` (336L) + `core/handoff/{extract.rs (355L), items.rs (188L), render.rs (200L), tests.rs (609L)}`
   - `crates/goat2-host-api/src/api/mcp_args.rs` (137L) + `api/mcp_args/{bot.rs (233L), machines_and_jobs.rs (222L), tasks_and_requests.rs (228L), threads.rs (545L), workspace_and_providers.rs (320L)}`
   - `crates/goat2-memory/src/taxonomy.rs` (344L) + `taxonomy/{detectors.rs (301L), entities.rs (370L), routing_index.rs (285L), tasks.rs (188L), text.rs (207L)}` (named `routing_index.rs` to stay clearly distinct from `crates/goat2-memory/src/index.rs`)
   - `crates/goat2-host-memory/src/memory/dream/model_tier.rs` (201L) + `memory/dream/model_tier/{consent.rs (230L), inventory.rs (265L), resolve.rs (319L), semantic.rs (340L), semantic_test_harness.rs (238L)}`
2. **Tighten unused internal visibility (lane, 2026-12-29)**:
   - `provider_catalog_pending` in `memory/dream/model_tier/inventory.rs` had 0 callers outside
     `inventory.rs` and triggered `unused_imports` when re-exported; made private in `inventory.rs`.
   - `SemanticTierOutcome` in `memory/dream/model_tier/semantic_test_harness.rs` is only returned by
     `run_optional_semantic_tier` and not named directly in `dream/tests.rs`; omitted from the
     `#[cfg(test)] pub(super) use` re-export list to keep `-D warnings` clean.
3. **Pure behavior-preserving deduplication (lane, 2026-12-29)**:
   - Unified the 4 sets of intra-module duplicates into single canonical helpers
     (`prepare_checkpoint_summary_handoff`, `build_handoff_turn_item`,
     `bounded_listed_omitted_ids`, `deserialize_with_client_request_id`, `has_left_boundary`,
     `is_short_acronym`, `is_history_heading`, `is_mem_comment`, `validate_pinned_candidate`,
     `filter_authorized_candidates`). No `crates/goat2-host-core/src` files or external crates were
     modified.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `feat/host-ports-api-memory-monolith-splits` | monolith-splits lane | `core/handoff/*`, `api/mcp_args/*`, `taxonomy/*`, `memory/dream/model_tier/*`, devlog | `ff83c7c6` (code split, 2026-12-29) |

## Verification Proofs

All checks run on commit `ff83c7c6` (observed now unless marked reported):

- `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-ports -p goat2-host-api -p goat2-memory -p goat2-host-memory` -> PASS: 1,562 passed, 0 failed, 1 ignored (`goat2-host-api`: 48; `goat2-host-memory`: 471 + 1 ignored; `goat2-host-ports`: 823; `goat2-memory`: 220).
- `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -p goat2-host-ports -p goat2-host-api -p goat2-memory -p goat2-host-memory -- -D warnings` -> PASS (0 warnings, 0 errors).
- `cargo fmt --all -- --check` -> PASS.
- `pnpm check:ratchets` -> PASS: `rust-file-lines-over-1000` lowered to `113 / 118` (4 files cleared), `suppression-without-reason` `0 / 0`, `check:regex-linear` 0 open.
- `python3 scripts/check-layers.py --manifests` -> PASS: 80 crates, 0 without a layer, 0 layer violations.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS: `discipline: 0 finding(s)`.
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
- `git diff --stat origin/goat2..HEAD -- crates/goat2-host-core/src` -> empty (0 lines).
- Max line count across all 23 modified/new `.rs` files -> 609 lines (`core/handoff/tests.rs`); max production file -> 545 lines (`api/mcp_args/threads.rs`).
- Cross-model C4 review (reported by independent review round 1 on Codex `anthropic/claude-opus-5-6` `high`, 2026-12-29, commit `ff83c7c6` vs `4bc33b8c`): **APPROVE**, 0 P0, 0 P1.
- `NOT RUN:` `scripts/disk-preflight.sh` reported 225 GB free space but exited 1 in `dev-machine-check` because the sandbox host lacks `kache` and `libssl-dev` (owner-only global setup); full-workspace `cargo test --workspace` outside the 4 target crates; direct upstream GOAT 1 repository diff.

## Open Gaps

- **P2 (pre-existing in base `4bc33b8c`, follow-up)**: `crates/goat2-host-ports/src/core/handoff.rs:136-145` (`prepare_provider_handoff_with_secrets`) passes `provider_secrets` only into `HandoffStrategy::CheckpointSummary`, while `FullThreadSummary` relies on `ApprovalValues` + `redact_text` without exact matching against `provider_secrets` (unlike `render_branch_carryover_from_lines`). Next step: open a focused security follow-up PR with a regression test.
- **P3 (comment citations outside write scope, fix-forward)**:
  - `apps/mobile-ios/Sources/Features/Settings/Memory/SettingsMemoryDreamConsentRules.swift:4` still cites `model_tier.rs:171-300` (now `model_tier/consent.rs:40`).
  - `crates/goat2-host-worktree/src/git_text_history.rs:210` still cites `core/handoff.rs:557-578` (now `core/handoff/extract.rs:109`).
  Next step: update both stale line-number comments in a small docs/comments cleanup PR.

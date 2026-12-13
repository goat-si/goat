# 2026-12-13 — Part 2-03 (§1.1, §1.2, §3.2, §3.3): MCP Schema Sanitizer & Diet, Skill Budget Isolation, Symlink Containment & Read Dedup

## Scope & Write Boundaries (C4)

- **Write scope**: `crates/goat2-host-mcp-catalog/`, `crates/goat2-host-skills/`, and this devlog.
- **Explicit exclusions**: `crates/goat2-host-mcp/` and `crates/goat2-host-mcp-dispatch/` (owned by open PR `#5841`), and **0 net lines** in `crates/goat2-host-core/src/`.
- **Phase split (transparent wiring status)**:
  - **Wired live in this PR**:
    - `crates/goat2-host-skills/src/skills/turn.rs::read_for_turn_with_policy` — isolates built-in skill turn budget (`BUILTIN_SKILL_TURN_BUDGET_CHARS = 20_000`, `MAX_BUILTIN_SKILLS_PER_TURN = 3`) from custom user/workspace skills while preserving `MAX_TOTAL = 48_000` and `MAX_SKILLS_PER_TURN = 8` total (guaranteeing `>= 28_000` UTF-16 units and `>= 5` slots for custom skills even under full built-in saturation, slicing truncated blocks cleanly after `sanitize_skill_body` expansion, and keeping mention order).
  - **Phase 1 pure-logic / host-helper libraries landed in this PR (ready for Phase 2 call-site wiring once `#5841` merges and host-core wiring opens)**:
    - `crates/goat2-host-mcp-catalog/src/sanitizer.rs` (`sanitize_mcp_schema`, `sanitize_mcp_schema_with_options`, `sanitize_mcp_payload`, `sanitize_mcp_payload_with_options`, `sort_json_keys`, `canonical_json_string`) — Phase 2 call site: third-party / external MCP tool listing & tool result normalization in `goat2-host-mcp` / `goat2-host-mcp-dispatch`.
    - `crates/goat2-host-mcp-catalog/src/lib.rs` (`ALWAYS_LOAD_META_KEYS`, `always_load_meta_map`, `with_always_load_meta`) — canonical shared constants/helpers at `+0 B` prompt budget impact without mutating `registry()` entries (preventing `_meta` leakage into `goat_describe detail:"full"`). Note: `goat2-host-mcp/src/mcp/listing.rs` already dual-emits both keys from `#5151` and can deduplicate onto this helper in Phase 2.
    - `crates/goat2-host-mcp-catalog/src/shapes.rs` (`INVALID_PARAMS_SCHEMA_HINT_MAX_BYTES = 8 * 1024`, `invalid_params_schema_hint`, `invalid_params_schema_hint_with_budget`) — bounded `$ref`/node/byte pre-pass + deterministic key sorting + top-level key truncation fallback. Phase 2 call site: `goat2-host-ports/src/mcp/mod.rs::invalid`.
    - `crates/goat2-host-skills/src/skills/budget.rs` (`format_first_turn_skill_index`, `BUILTIN_SKILL_INDEX_BUDGET_CHARS = 20_000`, `CUSTOM_SKILL_INDEX_BUDGET_CHARS = 20_000`) — isolated first-turn skill index pools omitting disabled and `disable-model-invocation` (`user_invocation_only == Some(true)`) entries and deferring full descriptions/bodies until activation. Phase 2 call site: session prompt builder in `goat2-host-core`.
    - `crates/goat2-host-skills/src/skills/instructions.rs` (`read_workspace_instruction_file`, `discover_workspace_instruction_files`, `B100-03`) — fail-closed in-root symlink containment for `AGENTS.md` / `CLAUDE.md` / `GEMINI.md` using Unix `OwnedFd` + component-wise `libc::openat(O_NOFOLLOW | O_CLOEXEC)` and final `O_NONBLOCK` (no parent/final TOCTOU, no FIFO hang). Phase 2 call site: workspace instruction loaders (`goat2-host-forge`, `goat2-host-core`).
    - `crates/goat2-host-skills/src/skills/read_dedup.rs` (`ThreadFileReadTracker`, `ThreadFileReadRegistry`, `content_sha256_hex`, `format_already_read_file_marker`, `H3-#7`) — two-phase delivery (`check` read-only + post-delivery `commit_delivered`), context-generation invalidation, out-of-order stale commit rejection, in-root canonicalization, XML attribute escaping, and bounded LRU eviction (`1_024` files / `256` threads + `remove_thread`). Phase 2 call site: thread `@file` mention pipeline in `goat2-host-core`.

## A-Gate Review History

- **Round 1** (`codex` / `anthropic/claude-opus-5-5`, `xhigh`): `CHANGES_REQUIRED` — identified 10 P1 items (DAG `$ref` DoS, standard `$schema` meta-schemas, keyword-aware traversal, opt-out non-string enum stripping, post-flattening top-level combinator rejection, `openat` TOCTOU/FIFO defense, avoiding live custom-skill budget shrinkage, avoiding `_meta` leak into `registry()`, preserving top-level MCP `content` images and dataless descriptors, and commit-after-delivery + context-generation + LRU dedup).
- **Round 2** (`antigravity` / `gemini-4-neon`, `high`, per updated review model policy): 9/10 P1s `PASS`, 1 remaining P1 (`invalid_params_schema_hint` must run bounded `$ref`/node/byte pre-pass before `shapes::compact_schema` to block 4-level 100-way DAG OOM) + 7 P2 notes. All resolved in implementation and covered by RED->GREEN unit tests.

## Verification

- Updated after final check run and Dual C-Gate review.

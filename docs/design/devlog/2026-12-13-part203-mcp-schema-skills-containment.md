# 2026-12-13 — Part 2-03 (§1.1, §1.2, §3.2, §3.3): MCP schema sanitizer and diet, skill budget isolation, instruction symlink containment, read dedup

## Goal

External MCP tool schemas reach models in a compact, deterministic and safe form (no external
`$ref` or `$schema` fetches, no expansion blow-ups); built-in skills can never crowd user and
workspace skills out of a turn; workspace instruction files load only from inside the workspace;
repeated unchanged `@file` mentions can be deduplicated.

## Scope and write boundaries

- Write scope: `crates/goat2-host-mcp-catalog/`, `crates/goat2-host-skills/` and this devlog.
- Untouched: `crates/goat2-host-mcp/`, `crates/goat2-host-mcp-dispatch/` (owned by #5841 while it was open)
  and `crates/goat2-host-core/src/` (0 lines).
- Baseline: `origin/goat2` `ab4dc06082` (#5841 merged).

## What is live and what is a helper

Live in this PR: `crates/goat2-host-skills/src/skills/turn.rs` (`read_for_turn_with_policy`, reached from
the turn start path). Every mentioned skill block is rendered first (body capped at `MAX_SKILL` UTF-16
units after closing-tag escaping), then placed in mention order within `MAX_TOTAL` (48,000). Built-in
blocks share a pool of `max(20_000, MAX_TOTAL - custom demand)`: built-ins alone always load in full,
and custom skills keep at least 28,000 units however many built-ins are mentioned. A block that does
not fit is left out whole and named in the "read in full" notice, as on the baseline; it is never cut
to fill the remaining space. `MAX_BUILTIN_SKILLS_PER_TURN = 3` matches the three named built-ins.

Pure-logic helpers, not called yet (call sites follow in `goat2-host-mcp` / `goat2-host-core`):

- `goat2-host-mcp-catalog` `sanitizer.rs`, `sanitizer_diet.rs`, `payload_guard.rs`: `sanitize_mcp_schema`,
  `sanitize_mcp_payload`, `sort_json_keys`, `canonical_json_string`.
  - Keyword-aware walk: tuple `items`/`additionalItems` arrays and `contentSchema` are schemas; literal data
    (`const`, `enum`, `default`, `examples`) is never read as schema.
  - References: only local JSON pointers (percent-decoded) are accepted, also under unknown or vendor
    keywords; a target is checked as a schema and expanded through the same walk, so chains resolve;
    an unresolved pointer fails closed. Data that still names a `$ref` after inlining is left out.
    `$id`, `$anchor`, `$dynamicAnchor`, `$recursiveAnchor`, `$vocabulary`, `$comment` and string `id` are dropped.
  - Budgets: depth 64, 4,096 structural nodes, 256 KiB; literal scalars cost bytes only (a 4,200-value
    string enum fits). A collapsed cyclic `$ref` copies `type` only when it is a valid type name.
  - Diet: redundant `additionalProperties: true`, safe-integer bounds, non-string enum noise,
    unrequested optional `null` branches, `application/json` string fallbacks (media type or format only);
    non-ASCII `\uXXXX` in `pattern` becomes the raw character (RE2 has no `\u`).
  - Flattening follows GOAT 1 `apps/server/src/mcp/advertisedJsonSchema.ts` at `916b5ccc1b2`: a tagged
    `anyOf` merges only when every branch requires the tag and all branches are closed or all open;
    differing branch properties become `anyOf` options; the parent's own keywords are kept and a
    conflict with them aborts. `allOf` merges plain objects with the same closure rule.
  - Root: a combinator root without an object wrapper is rejected; on an object wrapper, leftover
    `anyOf`/`oneOf`/`allOf` branches are folded in as optional properties and `not` is dropped; `{}` becomes
    `{"type":"object"}`.
  - Payloads: depth-32 nested image stripping and a 200-key cap; a top-level `image` or image
    `resource` content item keeps only its own payload fields.
- `lib.rs`: `ALWAYS_LOAD_META_KEYS`, `always_load_meta_map`, `with_always_load_meta` (+0 B prompt text;
  `registry()` unchanged; `goat2-host-mcp` listing already dual-emits both keys).
- `shapes.rs`: `invalid_params_schema_hint` (<= 8 KiB, same bounded pre-pass as the sanitizer).
- `goat2-host-skills` `budget.rs`: `format_first_turn_skill_index` with separate 20,000-unit built-in and
  custom pools counted in UTF-16 units, section header and omission line included.
- `instructions.rs`: `read_workspace_instruction_file` / `discover_workspace_instruction_files`. On
  Unix the checked canonical path is opened by walking it from `/` with `O_NOFOLLOW` on every component,
  so a root, ancestor or parent swapped for a symlink after the check is not followed. On Windows the
  final component is opened without following a reparse point and the path is resolved again after
  the open; a junction swapped into a parent folder in between is still followed (Unix-only
  guarantee). GOAT 1 `GitManager.readRepositoryInstructions` (`916b5ccc1b2`) realpath-checks without
  `O_NOFOLLOW`.
- `read_dedup.rs`: `ThreadFileReadTracker` / `ThreadFileReadRegistry` (commit after delivery, context
  generations, bounded LRU). GOAT 1 has no equivalent.

## Review history

- A-Gate round 1 (codex `anthropic/claude-opus-5-5`, xhigh): CHANGES_REQUIRED, 10 P1s (DAG `$ref` DoS,
  draft `$schema` allowlist, keyword-aware walk, non-string enum opt-out, top-level combinators,
  `openat` TOCTOU/FIFO, live custom budget, `_meta` leak, top-level content images, dedup commit order).
- A-Gate round 2 (antigravity, high): 9/10 PASS; the remaining P1 (bounded pre-pass before the
  `invalid_params` hint) was fixed.
- C-Gate round 1 on `a41d565167` (codex `anthropic/claude-opus-5-5` and codex `xai/grok-4.7`, xhigh):
  CHANGES_REQUIRED, 6 P1s, all fixed with tests that fail on `a41d565167`:
  external `$ref` through a vendor-keyword target and dangling chains; tuple `items`/`contentSchema` not
  walked; cycle collapse copying an uncharged `type` (229 KB input to 456 MB); tagged `anyOf` flatten
  dropping parent properties; the 20,000 built-in cap truncating the shipped built-ins (about 21.8k
  units) on turns with no custom skill; the instruction root opened without `O_NOFOLLOW`. P2/P3 fixed in
  the same change: cut-to-fit replaced by skip-whole, wrapper-root folding, enum literal budget,
  identity keywords, image resources, nested images under a preserved item, description-based JSON
  fallback, GOAT 1 closure and tag rules, UTF-16 index pools, percent-encoded pointers, `{}` roots,
  bounded `canonical_json_string`, RE2 pattern escapes, devlog verification.

## Verification

Observed on the fix commit (see the PR for the head SHA), base `ab4dc06082`:

- `cargo fmt --check`; `cargo clippy -p goat2-host-mcp-catalog -p goat2-host-skills --all-targets -- -D warnings`: clean.
- `cargo test -p goat2-host-mcp-catalog -p goat2-host-skills`: 32/32 and 74/74. The 12 new regression
  tests fail on the `a41d565167` implementation (8 in the catalog, 4 in skills) and pass on the fix.
- `cargo test -p goat2-host-core --lib prompt_budget`, `listed_contract_schemas_match_the_checked_in_schema_files`,
  `cargo test -p goat2-host-mcp --lib tool_listing`, `registry_contract`: see the PR body for the run on the head.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `pnpm check:ratchets`: every ratchet this change touches passes; `host-core-src-lines` is red on the
  base itself (110332/110330 at `ab4dc06082`, from #5833's `core/actor/finish.rs`), with 0 lines changed here.

NOT RUN: a Windows build of `instructions.rs` (no Windows target on the build Mac; CI's Windows
cross-check covers it). NOT RUN: workspace-wide `cargo test` and the `ci:*` opt-in jobs (fast CI only, per the
coordinator).

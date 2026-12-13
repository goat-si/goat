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
- Baseline: `origin/goat2` `f5ffafa725` (originally branched from `ab4dc06082` and rebased onto `f5ffafa725`).

## What is live and what is a helper

Live in this PR: `crates/goat2-host-skills/src/skills/turn.rs` (`read_for_turn_with_policy`, reached from
the turn start path). Every mentioned skill block is rendered first (body capped at `MAX_SKILL` UTF-16
units after closing-tag escaping), then placed in mention order within `MAX_TOTAL` (48,000) using a
two-pass budget: pass 1 enforces the 20,000-unit built-in pool floor so custom skills keep at least
`MAX_TOTAL - BUILTIN_SKILL_TURN_BUDGET_CHARS`, and pass 2 expands the built-in cap using only the custom
blocks that actually placed in pass 1 (charging each placed block its `\n\n` separator to match
`joined_utf16_len`). Built-ins alone always load in full, custom skills that cannot fit never starve a
built-in, and a block that does not fit is left out whole and named in the "read in full" notice, as on
the baseline. `MAX_BUILTIN_SKILLS_PER_TURN = 3` matches the three named built-ins.

Pure-logic helpers, not called yet (call sites follow in `goat2-host-mcp` / `goat2-host-core`):

- `goat2-host-mcp-catalog` `sanitizer.rs`, `sanitizer_diet.rs`, `payload_guard.rs`: `sanitize_mcp_schema`,
  `sanitize_mcp_payload`, `sort_json_keys`, `canonical_json_string`.
  - Keyword-aware walk: tuple `items`/`additionalItems` arrays and `contentSchema` are schemas; literal data
    (`const`, `enum`, `default`, `examples`) is never read as schema.
  - References: only local JSON pointers (trimmed and percent-decoded) are accepted, also under unknown
    or vendor keywords; targets are tracked by pointer identity for cycle detection and expanded through
    the same budget-bounded walk (checking each expanded object's own ref keywords and `$schema` so
    targets inside literal data fail closed without per-target revalidation). Literal data under
    `const`/`enum`/`default`/`examples` or vendor keywords that names a `$ref` is dropped under the
    shared expansion budget. `$id`, `$anchor`, `$dynamicAnchor`, `$recursiveAnchor`, `$vocabulary`,
    `$comment` and string `id` are dropped. `true` targets preserve sibling keywords.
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
  Unix the checked canonical path is opened by walking it from `/` with `O_NOFOLLOW` on every component
  and search-only directory flags (`O_SEARCH` on Apple, `O_PATH | O_DIRECTORY` on Linux/Android) so a
  traverse-only (0311) ancestor works while a root, ancestor or parent swapped for a symlink after the
  check is not followed. On Windows the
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

- C-Gate round 2 on `f2d0ec39ba` (codex `anthropic/claude-opus-5-5` and codex `xai/grok-4.7`, xhigh):
  all 6 round-1 P1s confirmed fixed; 2 new P1s found and fixed:
  1. Per-target `validate_schema_node` revalidation keyed on raw `$ref` string caused quadratic CPU
     (4.8–7.4s on ~460 KB schema reached via 1,300 percent-encoded spellings). Fixed by removing
     per-target revalidation, tracking active cycle targets by pointer identity, checking each expanded
     object's own ref keywords and `$schema`, and charging dropped literal-data ref scans to the shared
     expansion budget.
  2. `custom_demand` summed custom blocks that could not fit, shrinking the built-in pool to 20k and
     dropping `goat-docs` when 3 built-ins preceded 2 over-long (or 3 medium) custom skills. Fixed with
     two-pass placement (pass 1 at 20k floor; pass 2 expands `builtin_cap` from pass 1's placed customs
     with exact `\n\n` separator accounting).
  P2/P3 fixed in the same commit: drop literal data under `const`/`enum`/`default`/`examples` naming a
  `$ref`, `O_SEARCH`/`O_PATH` directory walk for 0311 traverse-only ancestors, preserve sibling keywords
  next to a `true` `$ref` target, trim refs in lookup, merge `properties`/`required` in
  `unwrap_single_branch`, render omission line when no index entry fits, accept root `type: ["object"]`.
- Final C-Gate review on `c58aede30f` (antigravity `gemini-4-neon`): confirmed all round-2 fixes, write
  boundaries and clean-room hygiene; caught 2 P1 gaps in `sanitizer.rs` (vendor `$ref`/`$schema` inside
  `$ref`-reached `default` targets, and non-object array nodes in schema positions / `dependencies`),
  both fixed with unified `validate_and_charge_unknown_value` and RED->GREEN regression tests.

## Verification

Observed on the rebased head (see PR for final head SHA):

- `cargo fmt --check`; `cargo clippy -p goat2-host-mcp-catalog -p goat2-host-skills --all-targets -- -D warnings`: clean.
- `cargo test -p goat2-host-mcp-catalog -p goat2-host-skills`: 35/35 and 77/77 passing.
- `cargo test -p goat2-host-core --lib prompt_budget`, `listed_contract_schemas_match_the_checked_in_schema_files`,
  `cargo test -p goat2-host-mcp --lib tool_listing`, `registry_contract`: passing.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `pnpm check:ratchets`: all ratchets passing after rebasing past #5846 (`host-core-src-lines` 0 lines changed here).

NOT RUN: a Windows build of `instructions.rs` (no Windows target on the build Mac; CI's Windows
cross-check covers it). NOT RUN: workspace-wide `cargo test` and the `ci:*` opt-in jobs (fast CI only, per the
coordinator).

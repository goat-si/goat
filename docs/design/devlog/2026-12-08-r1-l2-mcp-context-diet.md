# 2026-12-08 · R1-L2: MCP context diet, Antigravity 8 KiB describe fix, prompt-budget ratchet

Lane R1-L2, branch `goat2_r1_l2_mcp_context_diet`, rebased on `origin/goat2` `32ef773ec4`.

## Problem

Every GOAT agent session carried about 7 KB of resident rules before its first message. A third of it repeated
itself: the 2.3 KB `## Inline Live Visuals` section restated the orchestration Visuals rule and the
`html.render` catalog guide, and the `## GOAT MCP catalog` section restated the orchestration header
(`goat_describe` / `goat_call`). Separately, Antigravity caps an MCP result at 8,192 B, and
`goat_describe {path, detail:"full", includeOutputSchema:true}` for `project.list/read/create/update`
returned 9.4-12 KB (truncated). Nothing stopped the prompt from growing back.

## Change

- `crates/goat2-host-core/src/core/instructions.rs`: the visuals spec section is gone; one resident Visuals
  rule keeps the ladder, the external-tool ban, the `html.preview` opt-in and a pointer to
  `goat_describe {path:"html.render"}`. The catalog section became a `- Direct cells:` rule inside the
  orchestration section, whose header now names `{query}` search and `{path}` schema. Discipline, pull
  request, remote, waiting and authority prose tightened. Section headers that the Codex entry splitter and the ACP
  engine detect are unchanged.
- `html.render` guide (registry.json) now carries the full spec the prompt dropped (chart-json shape,
  `window.GoatViz`/`new Chart`, tab auto-follow, SVG rules, banned styles).
- `goat_describe`, `goat_call`, `goat_run` descriptions tightened; "no args lists resources" moved into
  the describe description.
- `catalog/project.json` output schemas: provenance descriptions, `$schema`, nonblank patterns and unused
  `$defs` removed; project.list's 4.3 KB of unreferenced defs dropped; project.create/update carry a compact
  typed Project schema (every field and type; nested script, icon and repository shapes detailed in project.read).
  A catalog test pins the field set, the required set and a type on every field against `goat2_contracts::Project`;
  it found `repositoryActionsEnabled` missing from the old schemas, now added.
- `prompt-budget` ratchet (`scripts/lib/ratchets-prompt-budget.ts`, fast CI through
  `pnpm check:ratchets`), all from checked-in files: the string literals in instructions.rs production code
  (minus the `MCP_CATALOG_GROUPS` index), the four resident skill cores in goat2-host-skills `builtin.rs`, the
  `CORE_SIGNATURE_PATHS` list that builds goat_call's "Common paths" (goat2-host-mcp caps the rendered text at
  1,500 UTF-16 units before compact signatures), and the listed MCP tools (name, description, input schema;
  goat_screen_run / goat_run schemas from `packages/contracts-rs/schema`, which a Rust test asserts equal the
  run-time catalog). A renamed source item or a listed tool with no schema source fails the ratchet.
- Exact per-profile bytes: `instructions_budget_tests.rs` renders five profiles through
  `compose_session_instructions` and pins `prompt_budget.json`
  (`PROMPT_BUDGET_WRITE=1 cargo test -p goat2-host-core --lib prompt_budget` refreshes it).
- goat2-host-mcp tests (outside the lane's files, test-only): the describe size test also checks
  `includeOutputSchema:true` for every path (<= 7,500 B); the two tests that asserted project.create was
  over 10 KB and truncated for Antigravity now assert it fits.

## Measurements (bytes / o200k tokens)

| Profile | Before | After |
|---|---|---|
| minimal (no GOAT tools) | 1,106 / 243 | 1,004 / ~220 |
| codex (Profile B) | 6,983 / 1,843 | 4,845 / ~1,230 |
| claude-code-mode | 7,265 / 1,945 | 5,127 |
| antigravity | 7,197 / 1,891 | 5,059 |
| bot | 6,662 / 1,759 | 4,717 |
| goat_describe tool | 948 / 225 | 928 / 227 |
| goat_call tool | 713 / 174 | 676 / 165 |
| goat_run tool | 2,203 / 637 | 2,145 / 623 |
| prompt-budget ratchet | 24,073 | 20,047 |

| describe full + outputSchema | Before | After |
|---|---|---|
| project.update entry | 11,945 | 6,995 |
| project.create entry | 10,569 | 5,494 |
| project.list entry | 9,403 | 2,272 |
| project.read entry | 7,774 | 4,337 |

The -67% target is not reached inside this lane. The rest of Profile B is the `goat_screen_run` input schema
(2.1 KB, generated from goat2-contracts and pinned equal by a goat2-host-mcp test), the `<browser>` and
`<screen_code>` cores (goat2-host-skills) and goat_call's host-generated "Common paths" (goat2-host-mcp).
Follow-ups: list a compact screen/code schema in tools/list, and trim the skill cores.

## Review (Terra gpt-6.1-terra xhigh)

- Plan audit: REQUEST_CHANGES (snapshot ratchet not gated by fast CI; pinned tests). Fixed: source-measured ratchet.
- Code review r1: REQUEST_CHANGES (P1 project output schemas lost typed fields; P1 ratchet missed skill cores). Fixed:
  typed Project schemas with a contract test, skill cores measured.
- Code review r2: REQUEST_CHANGES (P1 generated screen/code schemas and goat_call Common paths not gated). Fixed
  forward without a third round (owner rule: at most two rounds): measured from the checked-in contract schema files
  and the CORE_SIGNATURE_PATHS list, with a Rust equality test. Open P2 (fix forward): nested script, icon and
  repository shapes in the project.* output schemas are compact rather than complete.

## Verification

See the PR body for commands and results on the final head.

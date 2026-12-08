# 2026-12-09 · Part 2: prompt-budget ceiling relief (MCP catalog descriptions + instructions.rs variants)

Lane `goat2_part2_mcp_catalog`, based on `origin/goat2` `d4036f5e68f`. The `prompt-budget` ratchet sat at
19,592 / 19,592 B, so any follow-up that adds one line of agent-facing text was blocked.

## Measured before (`scripts/lib/ratchets-prompt-budget.ts`)

| Source | Bytes |
|---|---|
| instructions.rs string literals | 11,906 |
| resident skill cores (goat2-host-skills, not touched) | 2,389 |
| `CORE_SIGNATURE_PATHS` (goat2-host-mcp, not touched) | 266 |
| goat_describe / goat_call / goat_screen_run / goat_run listed | 928 / 676 / 1,733 / 1,694 |
| **total** | **19,592** |

The screen/run input schemas come from `packages/contracts-rs` and are pinned by an exact-acceptance test
(`listed_contract_schemas_accept_what_the_full_schemas_accept`), so they stay as they are.

## Change

1. **Listed tool descriptions** (`crates/goat2-host-mcp-catalog/src/registry.json`): goat_describe, goat_call,
   goat_screen_run and goat_run say the same in fewer bytes (the redundant tool-name prefix in each example, the
   parameter list the schema already carries, "lowering-only limits" kept as "limits only lower"). These bytes
   reach every engine on every turn: -93 B per session listing.
2. **instructions.rs variant duplication**: the ratchet counts every literal, and the file kept fixed copies of the
   same rule per surface: 3 orchestration headers, 8 child work variants plus 2 bot deltas, 4 models variants,
   6 lanes variants, 2 About GOAT variants, 2 visuals variants and 2 Antigravity notes. They are now composed
   from shared pieces (`child_work_rule`, `models_rule`, `lanes_rule`, `RULE_VISUALS` + `RULE_VISUALS_PREVIEW`,
   one header plus its example path). The rendered text of every variant is unchanged.
3. **Dead section removed**: `worktree_and_disk` (`## Worktree and disk`, 5 literals) was never composed into a
   prompt since the orchestration `- Workspaces:` rule took its place; only its own test called it. The
   compose-level test that the section stays out and the Workspaces rule stays in is kept.

## Result

| Measure | Before | After |
|---|---|---|
| instructions.rs literals (B) | 11,906 | 8,084 |
| listed tools (B) | 5,031 | 4,938 |
| **prompt-budget ratchet max** | **19,592** | **15,677** (-3,915, -20.0%) |
| `prompt_budget.json` profiles (rendered session prompt, B) | unchanged | unchanged |

Per-turn context saving is the 93 B of tool listing; the instructions.rs part removes duplicated variant literals
without changing any rendered prompt. The max is locked at the new measurement, so headroom stays 0 B: a follow-up
that adds resident text raises the max by its own growth and stays below the old 19,592 B for the first 3,915 B.

## Verification

- Rendered equivalence: a throwaway test rendered `orchestration_for_session` for all 8,192 subsets of the 13
  gating paths (x native/non-native x bot/non-bot) and the Antigravity `runtime_info_text` with and without
  GOAT tools, on the base and on this branch: 36,059,136 bytes, byte-identical (`cmp`). The first run caught a
  precedence slip (task.create without thread.launch but with thread.start must render the thread.start rule),
  fixed before commit.
- `cargo test -p goat2-host-core --lib` (1,458 passed), `-p goat2-host-mcp-catalog`, `-p goat2-host-mcp --lib`,
  `-p goat2-host --test session_instructions`; `cargo clippy -p goat2-host-mcp-catalog -p goat2-host-core
  --all-targets --no-deps -- -D warnings`; `cargo fmt --all --check`; `pnpm check:ratchets` (prompt-budget
  15,677 / 15,677); `node --test scripts/lib/ratchets.test.ts`; `node scripts/check-discipline.ts`;
  `node scripts/mcp-catalog-codegen.ts --check`.
- NOT RUN: Windows/Linux post-merge run; external MCP clients against the shorter descriptions.

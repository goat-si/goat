# Wave M1-M2: MCP prompt diet, Antigravity 8 KiB / 4 KB tool hazards, prompt-budget lock

## Goal
Every agent session pays fewer resident prompt bytes with no safety rule or tool contract lost;
no tool GOAT lists or describes is cut by Antigravity's 8 KiB tool-result cap or exceeds the
4,000 B per-entry ceiling; the gains are locked in `scripts/ratchets.json`.

## Baseline & Audit Evidence
Baseline `origin/goat2` at `fa78adffd9` (2026-12-09).

- Observed: `pnpm check:ratchets` prompt-budget 15562 / 15562; host-core-src-lines 165331;
  rust-file-lines-over-1000 227.
- Observed: `prompt_budget.json` profiles minimal 983, codex 5356, claude-code-mode 5638,
  antigravity 5570, bot 5207 B; listed tools goat_describe 903, goat_call 651, goat_screen_run 1692,
  goat_run 1692 B.
- Observed (node over `crates/goat2-host-mcp-catalog/src/catalog/*.json`): under the Full tool
  listing `project.update` is listed at 4377 B (name + description + input schema), the only entry
  over 4,000 B; next are task.create 3453, schedule.create 3283, thread.launch 3001.
- Observed (red test below): `goat_describe {path:"screen.run", detail:"full", topic:"all"}` is
  25,051 B on the wire; an Antigravity caller gets a 1 KB preview and a "re-read with a smaller
  limit" hint that cannot help a single document. `SCREEN_TARGET_API` alone is 22,066 B; every
  other topic is 2.3-4.1 KB.
- Observed: `instructions.rs` was 2726 lines (1281 production, 1440 inline tests).
- Inferred from code: the orchestration header repeated what the listed `goat_describe`
  description says about `query`/`path`; the `pull_request.action` rule listed the states its
  catalog description lists; in sessions without native subagents the Child work rule said
  "set/verify `target` options" next to a Models rule that says "pass `target:{...}` on <path> &
  verify"; the phone core's "(observe, tap, swipe, type, open app)" restated "drive all UI".

## Decisions
- The "-67%" target is not reachable without dropping rules: after #4817 the resident text is
  already rule-dense, and the two largest listed tools (goat_screen_run, goat_run, 1692 B each) are
  generated contract schemas whose `limits` block is wire contract. Only text that another resident
  source already carries was cut. The visuals spec words and the Antigravity schedule warning stay:
  tests pin them from an earlier review.
- `project.*` input schemas: drop `$schema`, root `title` and root `description` (annotations;
  the description duplicated the tool description and cited v1 source lines) and inline single-use
  `$defs`. Proof of losslessness (node, one-off): fully inlining `$defs` and dropping those three
  annotations gives canonically identical schemas before and after for all four entries, and every
  other entry field is unchanged. project.update 4377 -> 3584 B, create 2672 -> 2138, list
  1162 -> 991, read 552 -> 360.
- `screen.run` topic over the caller's cap: `describe::refuse_screen_topic_over_cap` (goat2-host-mcp)
  answers `invalid_params` naming the topics that fit, applied where the grant's cap is known
  (`server_handler.rs` surface.describe). Remote MCP lists no screen.run (`screen_capable=false`);
  goat_call into goat_describe is a refused meta hop. Engines with the default 32 KiB cap still get
  "all" whole.
- Child work and Models: the target-options clause is dropped only when the Models rule is rendered
  for the same path (`models_target`), so no listing loses the instruction.
- Split: `instructions_catalog.rs` (the parity index and the direct cells rule),
  `instructions_framing.rs` (message sender and remote report framing), `instructions_tests.rs`;
  test-only views (`orchestration`, `orchestration_with_options`, `session_text`,
  `runtime_info_text`) moved into the tests. `ratchets-prompt-budget.ts` measures the production
  parts of all three instructions files, so moving text between them cannot fake a drop.

## Verification
- Red first (observed, before the fix, commit `34fb57ca2b`):
  `every_listed_tool_fits_the_4_000_byte_ceiling` failed `[("project.update", 4377)]`;
  `screen_topic_all_over_the_caller_cap_names_the_topics_that_fit` failed with
  `truncated:true, originalBytes:25051, maxBytes:8192`. Both pass after `818aa1aaf0`.
- After (observed, `prompt_budget.json` and o200k_base / cl100k_base token counts of the dumped
  profiles):

  | profile | bytes before | bytes after | tokens o200k before -> after | tokens cl100k before -> after |
  |---|---|---|---|---|
  | minimal | 983 | 983 | 212 -> 212 | 214 -> 214 |
  | codex | 5356 | 5195 (-3.0%) | 1359 -> 1314 | 1357 -> 1311 |
  | claude-code-mode | 5638 | 5477 (-2.9%) | 1461 -> 1416 | 1458 -> 1412 |
  | antigravity | 5570 | 5409 (-2.9%) | 1407 -> 1362 | 1406 -> 1360 |
  | bot | 5207 | 5041 (-3.2%) | 1317 -> 1275 | 1315 -> 1273 |
  | goat_describe tool | 903 | 851 | 223 -> 211 | |
  | goat_call, goat_screen_run, goat_run tools | 651 / 1692 / 1692 | unchanged | | |

- Ratchets (observed, `pnpm check:ratchets`): prompt-budget 15562 -> 15403 (-100 B resident text,
  -59 B literals of the test-only helpers that left the measured production files: skill keys and
  env names, never sent to agents); rust-file-lines-over-1000 227 -> 226 (instructions.rs 2726 -> 749
  lines); host-core-src-lines 165331 -> 165300. Ceilings lowered to these numbers.
- `cargo check --workspace --all-targets` exit 0; `cargo fmt --all --check` exit 0;
  `cargo clippy -p goat2-host-core -p goat2-host-mcp-catalog -p goat2-host-skills -p goat2-host-mcp
  --all-targets -- -D warnings` exit 0 (one `unnecessary_lazy_evaluations` fixed after the review head).
- Tests (observed, `RUST_TEST_THREADS=4`): goat2-host-mcp-catalog 9/9, goat2-host-skills 55/55,
  goat2-host-mcp 188/188, goat2-host-core lib 1444 passed / 3 ignored, goat2-host integration
  session_instructions 8, mcp_control_extended 10, projects_lifecycle 9, mcp_part5_ops 10,
  artifacts_mcp 10, mcp_schedule 12, bot_runtime 102, memory_injection 1, mcp_client_tokens 12,
  acp_registry 37 (all passed).
- `pnpm check:ratchets` exit 0; `python3 scripts/v1-lift.py --check` 0 problems;
  `node scripts/check-discipline.ts` 0 findings.

NOT RUN: `cargo test --workspace` (full suite is the batch CI's job); a live Antigravity session
reading `topic:"all"` (covered by the HTTP grant test with the antigravity driver token); full CI
on another OS.

2026-12-10: merged `origin/goat2` `9a48b0d03a` once (conflict in `scripts/ratchets.json` only; it
had lowered the same two ceilings). Measured on the merged tree: rust-file-lines-over-1000 223 (its
224 minus this lane's one), host-core-src-lines 163988 (its 164019 minus this lane's 31),
prompt-budget 15403; ceilings set to those. Instructions tests 28/28 and catalog tests 9/9 on the
merged tree.

## Review
Grok 4.7 xhigh, one round at `d4c2628b80` (plan audit and code review together; the plan audit did
not run before the build).

- P1 (fixed): with native subagents off and `task.create`, `thread.launch` and `thread.start` all
  listed, the Child work rule names local `thread.start` beside `task.create`, but the dedup dropped
  its `target` clause though the Models rule names only `task.create` (the claude-code-mode
  profile). Red first: `child_work_keeps_target_options_for_a_path_the_models_rule_does_not_name`
  failed on the rendered rule; a rule naming both paths now keeps the clause. claude-code-mode is
  5477 B (was 5448 B with the gap).
- P3 (noted): `refuse_screen_topic_over_cap` names the remaining topics without measuring them;
  the largest (`tab`) is about 7.1 KB on the wire, under 8,192 B. P3: the phone core and the
  `goat_describe` ranking parenthetical are cuts with every prohibition kept; project schema
  compaction confirmed lossless; the 59 B of test-only literals in the ratchet drop accepted.
- GOAT 1 (`packages/v1/provider-core/src/server/orchestrationInstructions.ts:27`) names only
  `task.create` for target options; its pull-request block never listed action verbs.

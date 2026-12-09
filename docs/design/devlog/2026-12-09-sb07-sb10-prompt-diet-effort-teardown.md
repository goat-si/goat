# SB-07 prompt diet and SB-10 effort pinning / zero-orphan teardown

## Goal
Every agent session pays fewer resident prompt bytes with no security rule lost; the automatic
first-message title never competes with the person's first prompt; a model's reasoning effort is
never dropped between the saved selection and the provider; no provider child outlives its session.

## Baseline & Audit Evidence
Baseline `origin/goat2` at `7cc3109adb` (2026-12-09).

- Observed: `pnpm check:ratchets` prompt-budget 15673 / 15677.
- Observed: `prompt_budget.json` profiles minimal 1004, codex 5531, claude-code-mode 5813,
  antigravity 5745, bot 5403.
- Inferred from code: `<screen_code>` repeated the phone routing rule that `<phone_use>` carries in
  full (`crates/goat2-host-skills/src/skills/builtin.rs`); bot rules said "(if on)" / "(if enabled)"
  on paths already gated by `listed`; the Discovery rule repeated the `goat_describe` tool
  description's "never proves absence".
- Inferred from code: the first-message title job was spawned at input accept and started its
  provider process at once, beside the thread's own first start
  (`crates/goat2-host-core/src/thread_actions/title.rs`, `core/actor/accept.rs`).
- Inferred from code: `title.rs` and `git_text.rs` read only an option named `reasoningEffort`;
  Claude and fx name theirs `effort` (`crates/goat2-engine-claude/src/models.rs`,
  `crates/goat2-engine-acp/src/probe_fx.rs`), so a Claude background model ran at its default effort.

## Decisions
- The `<screen_code>` phone sentence is dropped only when `<phone_use>` is resident (`phone_use`
  needs device access, so sessions without it keep the fallback sentence).
- The `## GOAT artifacts` heading stays: `## ` headings split Codex instruction entries.
- The first title waits for the thread's first run to reach its engine, or for no run to be pending,
  at most `FIRST_RUN_WAIT` (20 s), counted toward the 120 s title deadline.
- One reader for effort: `instructions::extract_reasoning_effort` with
  `bot::models::is_reasoning_option_id` (`reasoningEffort`, `effort`, `thinkingLevel`,
  `reasoning_effort`, `thought_level`), used by the prompt, titles and git text generation.
- Zero-orphan: Codex engine-level guards for shutdown and drop (Unix); helper shutdown files of #4771
  are not touched.

## Verification
- Red first (observed, unchanged code): `the_title_call_keeps_the_background_model_s_effort_under_any_reasoning_option_name`
  failed with `[None]` vs `[Some("high")]`; `the_first_title_waits_until_the_first_run_reached_its_engine`
  failed with "the title reached its provider while the thread's own start was still held".
- Codex teardown guards passed on unchanged code (verification of existing group kill).
- After: profiles minimal 983 (-21), codex 5356 (-175), claude-code-mode 5638 (-175),
  antigravity 5570 (-175), bot 5207 (-196); prompt-budget ratchet 15562 (-111), ceiling lowered to it.
- After: `thread_title` 21/21, `session_instructions` 8/8 (three reruns at `RUST_TEST_THREADS=4`; one
  earlier run timed out on a titled thread whose path the title wait never enters), `artifacts_mcp`
  10/10, `goat2-engine-codex` engine tests 143/143, `goat2-host-skills` 55/55, `goat2-host-core` lib 1468
  passed with 1 failure that is already on the baseline
  (`runtime_locations::tests::the_record_holds_each_runtimes_default_instance_binary` expects no `grok`
  binary; the file is not touched here).
- `cargo fmt --check`, `cargo clippy -D warnings` (host-core, host-skills, engine-codex, host; all
  targets), `pnpm check:ratchets`, `v1-lift --check` (0 problems), `check-discipline` (0 findings).

## Review
Grok 4.7 xhigh, one round (plan audit and code review together; the plan audit did not run before
the build). No P0/P1. Folded: P2 Pi's effort option id is `thinking` (`is_effort_option_id`).
Fix forward (P2): ACP text generation rewrites the effort onto option id `reasoningEffort`
(`crates/goat2-engine-acp/src/text_generation.rs`), while fx reads `effort` and Antigravity reads
`thought_level`, so their background effort still falls back to the agent default. P3: the
negative window of the first-title test is a bound, so a late title task could pass it without the
wait; `kill(pid, 0)` counts a zombie as alive on macOS.

NOT RUN: 50-run CPU-load proof of the new fake-child tests; macOS run of the Codex teardown guards.

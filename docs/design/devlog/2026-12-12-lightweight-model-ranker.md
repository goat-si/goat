# Shared lightweight Auto model ranker (2026-12-12)

Status: built, reviewed (A-gate and C-gate, one round each, both PASS), PR open. Base `origin/goat2` `16b6fb7d64`.

## Goal

One source of truth for the lightweight Auto model choice. Memory Dreaming (#5506) and background text
generation (thread titles, next-prompt suggestions from #5496, commit and PR text) rank the models they
may run with the same chain: Codex `gpt-6-luna`, then Claude `claude-haiku-5-5`, then Antigravity
`gemini-4-hydrogen`, then the lowest-tier light model the live catalogs list. The settings stay separate:
`memoryDreamModel` (person only, multi-turn sandboxed MCP runner, Deterministic only mode) and
`textGenerationModelSelection` / `promptSuggestions` (agent writable, single-turn tool-free completion,
Claude native suggestions first) keep their keys, permission classes and runtimes.

Class C3: it crosses goat2-host-kit, goat2-host-memory and goat2-host-worktree and changes which model
text generation runs on in Auto. No wire, contract or settings change, no apps/web change, no
goat2-host-core production lines.

## Baseline & Audit Evidence

Read on `16b6fb7d64` (inferred from code):

- `crates/goat2-host-memory/src/memory/dream/model_rank.rs` held the chain (`priority_auto_dream_rank`,
  hardcoded slugs), the light keywords, the non-chat filter and the lowest-tier key;
  `model_tier.rs` `resolve_agentic_dream_model` ran its own two-stage loop over them.
- `crates/goat2-host-worktree/src/text_generation_route.rs` held a second slug table
  (`preferred_text_model`, `configured_text_model`: v1 `DEFAULT_TEXT_GENERATION_MODEL_BY_PROVIDER` and part
  of `DEFAULT_MODEL_BY_PROVIDER`) and v1's fixed driver order. Titles
  (`goat2-host-core/src/thread_actions/title.rs`), the prompt suggestion fallback
  (`goat2-host-core/src/prompt_suggestions.rs` through `EngineGitTextGenerator`) and git text all call
  `git_text::text_generation_route`, which calls it.
- `textGenerationModelSelection` is never empty in Rust or TS: a settings file without it reads as the
  contract default `codex` / `gpt-6-luna` / `reasoningEffort: low`
  (`crates/goat2-contracts/src/settings.rs` `default_text_generation_model_selection`), and Settings'
  reset writes the same value (`packages/goat2-client/src/settings.ts`
  `DEFAULT_TEXT_GENERATION_MODEL_SELECTION`).
- The Dreaming reason strings (`priority_1_gpt_6_luna`, ...) are read by no client (rg over apps and
  packages).
- `cxc map` is not available in the installed packaged cxc ("available from a repo checkout only");
  consumers were mapped with rg.

## Decisions

1. The catalog and ranker live in `crates/goat2-host-kit/src/lightweight_model.rs` (layer 1; host-memory and
   host-worktree are layer 2). Owner brief.
2. One table, mirrored from `packages/contracts/src/model.ts` and guarded by a drift test that parses that
   file (owner steering: data driven, one place, drift test). The TS runtime is unchanged: importing a JSON
   file into `@goat2/contracts` would change every web, desktop and mobile bundle for no behavior gain.
3. Live catalog metadata first: the chain matches catalog slugs and aliases, legacy, custom, non-text and
   non-chat models are skipped, and light models are found by id keywords, so a new light model needs no
   code edit.
4. Auto for text generation is the contract default selection (what an unset field reads as and what reset
   writes). Any other selection is a pin and runs exactly as before (saved when it can run, else v1's
   order). A pin to exactly the default is indistinguishable from Auto; Auto picks the same model whenever
   Codex can run it. A test keeps the contract default, the goat2-client reset literal and model.ts's default
   model and effort equal (A-gate finding 3).
5. Text generation Auto counts only chain steps and light models. With none, it keeps v1's order and per-driver
   text model (`composer-2`, `opencode/big-pickle`, ...), which beats an arbitrary heavy model.
6. Dreaming keeps its exact behavior: same eligibility filter, same tie-breaks (chain step then pool order;
   lowest-tier key then pool order), same reason strings, now produced by the shared ranker.
7. Review round fixes (C-gate 1-4, A-gate 1-3, all P2/P3): text generation has no prices, so its light models
   rank by its preference order (v1's provider order, then catalog order) through the ranker's `cost_rank`,
   never by id; drivers whose text model keeps the model configured in that tool (`"default"`: OmO, Pi, Muse)
   stay out of Auto; any spelling of Luna on the saved instance keeps the default's low effort; the drift
   parser reads quotes, `as const`, wrapped lines and comments; a Dreaming test pins the tie-breaks.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/912fb4fa` | this lane | ranker, Dreaming delegation, text generation Auto | see the PR head (2026-12-12) |

## Verification Proofs

RED on `16b6fb7d64` with the first tests only:

- `cargo test -p goat2-host-worktree --lib text_generation_route`: 3 failed, 8 passed. Auto picked
  `cursor/composer-2` where the chain wants `antigravity/gemini-4-hydrogen` and where a light model is listed,
  and `opencode` where a configured Claude instance's `claude-haiku-5-5` comes first.
- `cargo test -p goat2-host-core --lib prompt_suggestions`: the new live-host test failed: the fallback call ran on
  Cursor (its answer "Open a pull request" showed) where the chain wants Antigravity's `gemini-4-hydrogen`. Its first
  version failed for a harness reason (no provider list yet); the helper now waits for every fake's check first.

RED on `1474d666f6e` (first build) for the review findings: 3 failed. The lowest tier picked OpenCode's
`anthropic/claude-haiku-4-5` over Cursor's `gpt-5.4-mini` by id; Pi's catalog model replaced its configured
model; a dated Luna slug ran with `options: None`.

GREEN on the final head:

- `cargo test -p goat2-host-kit --lib lightweight_model`: 9 passed (chain order, ties, aliases and prefixes,
  reason strings, chain invariants, model.ts drift, Auto sentinel drift, parser reformatting, configured-model
  drivers).
- Drift tests proven by mutation, each file restored with `git checkout`: Claude's text model in model.ts set to
  `claude-haiku-6-0` fails "TEXT_GENERATION_MODEL_BY_DRIVER drifted from model.ts"; the goat2-client reset effort set
  to `medium` fails "DEFAULT_TEXT_GENERATION_MODEL_SELECTION drifted from the contract default".
- `cargo test -p goat2-host-worktree --lib text_generation_route`: 13 passed.
- `cargo test -p goat2-host-memory`: 282 passed. The new `auto_ties_keep_the_pool_order` also passes with base's
  `model_rank.rs` and `model_tier.rs` checked out (then restored), so it pins base behavior.
- Host suites, `cargo fmt --all --check`, clippy, layers, discipline and ratchets on the final head: listed in
  the PR.
- Failing on the final head and, inferred, on the base too: `goat2-host-core`
  `command_value_stays_small_enough_for_the_debug_command_stack` (`CommandValue` 8,296 B over 8,192 B; the type
  is in `goat2-contracts`, which this branch does not change) and `goat2-host --test mcp_control_extended`
  `environment_settings_schema_covers_all_host_settings_and_filters` (52 settings against 51; this branch adds no
  setting). `pnpm check:ratchets` fails on two TS ratchets this branch does not touch (`loop-string-concat`
  221/217, `web-components-dir-files` 715/713; the diff has no TS or TSX file).

NOT RUN: `cxc map` (not in the installed packaged cxc); the two pre-existing failures on a base build (inferred
from the diff); a live provider call (fakes and probe fixtures cover the routing); web or mobile screenshots (no UI
change).

## Open Gaps

- General Settings `ModelChip` "Auto" affordance for the text generation model: follow-up after lane P14-4b
  lands (apps/web is out of scope here). Auto there means writing the default selection, which reset already does.
- Text generation Auto has no prices (`model_price_and_context` lives in goat2-host-core); light models rank by
  preference order. Passing prices would let it match Dreaming's cheapest-first order.

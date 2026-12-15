# Tab Next-Prompt Suggestions Accuracy & Timing (2026-12-16)

Status: built, verified, pending exact-head review. Base `origin/goat2` `46568470ab2`.

## Problem

Users reported that composer Tab next-prompt suggestions (`promptSuggestions`) had low accuracy and often felt like something the agent decided mid-turn rather than the human's genuine next follow-up prompt.

## Root Causes Found

1. **Claude native permanent desynchronization (`crates/goat2-engine-claude/src/engine/prompt_suggestion.rs`, `inner_messages.rs`, `inner_turns.rs`)**:
   - `SuggestionTurn` incremented `stale` whenever a new turn started while `owed` was still `Some`. Because Claude suppresses suggestions on early turns and whenever silence is best, `owed` remained `Some`, setting `stale = 1` on turn 2. When turn 2's genuine suggestion arrived, `arrived()` decremented `stale` to 0 while leaving `owed = Some(turn2)` intact — so turn 3 set `stale = 1` again, permanently dropping every subsequent native Claude suggestion for the session and falling back to the 1-turn lightweight model.
   - `inner_messages.rs` also called `suggestion_turn.finished(&turn_id)` on `Failed` and `Interrupted` turns, and `inner_turns.rs` did not clear or guard `suggestion_turn` during idle background wakes (`state.wake.is_some()`).
2. **Mid-turn commentary, async deliveries, spilled blobs, steers, and missing prior turns (`crates/goat2-host-kit/src/prompt_suggestion.rs`)**:
   - `run_context` took the last `AssistantMessage` without checking `AssistantMessagePhase` (`Commentary` vs `FinalAnswer`) or `AssistantDelivery::Async`, allowing trailing commentary or commentary-only runs to leak into the prompt.
   - `run_context` never resolved `ItemCompleted.blob`, so final answers over `BLOB_THRESHOLD_BYTES` (64 KB) sent only the 2 KB log-line head prefix instead of the true conclusion.
   - `run_context` read only `RunStarted.input_ids`, missing accepted mid-run steers (`InputDelivered { outcome: Accepted }`) and queued edits (`InputChanged`), and carried zero prior turns (so terse follow-ups like `"ㅇㅇ"` lost original user intent and style).
3. **Agent-decision prompt framing & silence filter gaps (`crates/goat2-host-kit/src/prompt_suggestion.rs`)**:
   - `build_prompt` asked for `"the one short instruction"` without a user-perspective test, multi-turn continuity, register matching, or strong silence bias, causing lightweight models to invent assistant-planned next steps.
   - `accept()` lacked guards for Korean/English mid-turn narration and status reports (`"먼저 ... 보겠습니다"`, `"수정했습니다"`, `"추천합니다"`, `"I've fixed..."`, `"Looking into..."`), Korean meta-silence (`"없음"`, `"제안 없음"`), Korean `-(으)ㄹ까` / `나요` questions, labeled prefixes (`"Suggestion:"`), multi-sentence outputs, punctuation-only junk (`"..."`), attachment placeholders, and user/answer echoes.
4. **Host timing & redaction hardening (`crates/goat2-host-kit/src/background_text.rs`, `crates/goat2-host-core/src/prompt_suggestions.rs`)**:
   - `SuggestionBook::attach` now verifies the run is still eligible before storing a fallback handle and aborts any displaced/stale job; `observe` also clears on `InputSteering`.
   - `fallback` re-reads the thread card after `NATIVE_GRACE`, resolves blobs, redacts all context fields (including live approval values via `redact_handoff_text`), rejects any model answer that trips redaction, and applies `accept_for_context`.

## Changes

- `crates/goat2-engine-claude/src/engine/prompt_suggestion.rs`, `inner_messages.rs`, `inner_turns.rs`: removed broken `stale` counter; mark `owed` only on `TurnOutcome::Done`; clear on start, non-`Done`, and idle wake; drop suggestions while `turn` or `wake` is active.
- `crates/goat2-host-kit/src/prompt_suggestion.rs` & `prompt_suggestion_tests.rs`: added `PriorTurn`, blob-aware/phase-aware/steer-aware `run_context_with_blobs` & `read_run_context`, `RunContext::redact_with`, upgraded `build_prompt`, hardened `accept`, and added `accept_for_context`.
- `crates/goat2-host-kit/src/background_text.rs` & `background_text_tests.rs`: run-checked `attach` and `InputSteering` clear.
- `crates/goat2-host-core/src/prompt_suggestions.rs` & `prompt_suggestions_tests.rs`: wired blob reading, post-grace card read, `redact_handoff_text`, `accept_for_context`, and run-checked `attach` while staying within `host-core-src-lines`.

## Independent Review Round 1 (`codex / gpt-6.3-astra`, high, default)

Reviewed `76db62611a1d6718dd3fc5f58252f5558504ebc0`: `0 P0 / 1 P1 / 4 P2 / 1 P3` (FAIL). All findings addressed in the follow-up commit:

- **P1 (redaction before clipping)**: removed clipping of `PriorTurn` fields inside `run_context_with_blobs`; `context.redact_with` now redacts full unclipped history and `build_prompt` performs clipping afterward. Added boundary-spanning `Authorization: Bearer` regression tests on both `PRIOR_USER_MAX_CHARS` and `PRIOR_ANSWER_MAX_CHARS`.
- **P2 (provenance)**: `is_human_authored_input` rejects MCP/agent-launched inputs (`created_by != User`, `sender_thread_id.is_some()`, `creation_source` outside `Web`/`Mobile`).
- **P2 (`PartialAnswer`)**: excluded `AssistantMessagePhase::PartialAnswer` alongside `Commentary`.
- **P2 (bounded blob + fail-closed)**: host-core now uses `store.read_blob_bounded(..., pure::MAX_BLOB_READ_BYTES)` (512 KiB) and `resolve_final_answer` fails closed when a spilled blob is over cap or unreadable instead of falling back to the 2 KB log-line prefix.
- **P2 (Claude multi-turn wire proof)**: added `wire/prompt_suggestion_multi_turn.ndjson` + integration test proving silent turn 1 + mid-turn stray drop + turn 2 suggestion delivery.
- **P3 (curly apostrophes & Korean status endings)**: normalized `’`/`‘` to `'` in `accept()` and added Korean completion/status suffixes (`마쳤습니다`, `해결했습니다`, `파악했습니다`, `통과했습니다`, etc.).

## Verification

- `cargo test --locked -p goat2-host-kit` (291 passed, 0 failed)
- `cargo test --locked -p goat2-contracts` (passed, 0 failed)
- `cargo test --locked -p goat2-engine-claude --test prompt_suggestion` (3 passed, 0 failed)
- `cargo test --locked -p goat2-engine-claude --lib prompt_suggestion` (4 passed, 0 failed)
- `cargo test --locked -p goat2-host-core -- prompt_suggestions` (11 passed, 0 failed)
- `cargo clippy --locked -p goat2-host-kit -p goat2-host-core -p goat2-engine-claude -p goat2-contracts --all-targets -- -D warnings` (passed, 0 warnings)
- `cargo fmt --all -- --check` (passed)
- `python3 scripts/check-layers.py --manifests` (ok, 67 crates, 0 violations)
- `pnpm check:ratchets` (passed, 0 regressions)
- `NOT RUN`: live Claude CLI / live LLM end-to-end prompt-eval run (covered by deterministic fake-engine host tests and pure prompt/filter/context suites).

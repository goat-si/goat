# 2026-12-09 Memory v2: duplicate facts in L1 slots and per-turn recall

Branch `goat2_memory-v2-dedupe` from `origin/goat2` @ `7cc3109adb`. Scope: `crates/goat2-memory/` and
`crates/goat2-host-memory/` only.

## Goal

A fact the user or an agent records more than once costs its L1 prompt budget once, and a fact that
lives on two memory pages is recalled once per session. No model call is involved.

## Audit (inferred from code at `7cc3109adb`, each confirmed by a red-first test)

The dream L1 planner (`crates/goat2-host-memory/src/memory/dream/l1_plan.rs`) already collapses
equivalent bullets with `are_ordered_equivalent_claims` (dates, case, punctuation, Hangul particles,
numbers, paths, operators). Duplicates still reached the prompt through three other paths:

1. `MemoryStore::remember` (`crates/goat2-memory/src/store_remember.rs`) minted a fresh `m-<uuid>`
   when no `memory_id` was given, so `upsert_memory_block` never matched and every repeat appended
   another block to L1 `MEMORY.md` plus another episodic record.
2. The L1 slot builder (`crates/goat2-memory/src/context.rs`, `load_v2_slot`) passed repeated lines
   through verbatim. Plain prose lines are never touched by the dream planner, and hand edits or
   sync merges can repeat bullets between dreams. The red test injected 31 copies of one line
   before truncation cut off the facts after it.
3. Per-turn recall (`crates/goat2-host-memory/src/memory/recall.rs`) deduplicated by
   `(page, section_hash)` only, so the same fact on two pages filled two of the recall hits and the
   second copy came back on the next turn.

## Decisions

- `remember` without an id reuses the id of a single-bullet `mem:` block whose whitespace-collapsed
  text is equal (`find_memory_id_for_text`, `crates/goat2-memory/src/lib.rs`). It reports
  `replaced: true` and skips the episodic append. Exact text only: paraphrases stay with the dream.
- The L1 slot keeps the first copy of a repeated content line (bullet marker and whitespace runs
  ignored, case and dates significant). Headings, fenced code and lines without letters or digits
  stay. `shared_l1_slot_occupancy` keeps measuring the text before this step, so on-disk duplicates
  still raise dream pressure and a dream removes them from the file.
- Recall drops a chunk whose snippet text matches a better-ranked chunk, and marks the dropped
  copies injected when the kept copy is injected.

## Proof (observed on `lidge`, Linux)

- Red before the fix: `store_core::remember_same_text_twice_without_id_keeps_one_l1_block`,
  `context::tests::repeated_slot_lines_are_injected_once_and_free_their_budget`,
  `recall::tests::same_fact_on_two_pages_is_recalled_once_and_not_reinjected_later`.
- Green after: `cargo test -p goat2-memory` (all binaries), `cargo test -p goat2-host-memory --lib`
  253 passed.

NOT RUN: macOS / Windows test runs (post-merge on the other OS per review rules).

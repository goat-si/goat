# 2026-12-08 memory receipt dedup

Branch `goat2_fix_memory_receipt_dedup`, base `goat2` @ `6c49e20b8f`.

## Problem

One turn showed "Recalled 40 memories" while the memory store held 33 files. The web row counts the host
receipt's `recalled` + `provided` entries. `push_entry_to_receipt` in
`crates/goat2-host-memory/src/memory/receipts.rs` deduplicated only `recalled_ids` and always appended to
`entries`, so every `memory.search` call (`mcp.rs` `record_search`) re-added each hit, several hits in one
file each got an entry, and recall chunks (`file#L<line>`) or search hits for an already provided file
(`MEMORY.md`, `USER.md`) were added again.

## Wiring checked

| Layer | Producer | Receipt call |
|---|---|---|
| L1 context | `context.rs` `record_frozen_l1_receipt` | `record_provided` |
| Turn recall | `recall.rs` `record_recall_receipt` | `record_recalled_items` |
| Tool search | `mcp.rs` `handle_search` | `record_search` |
| Store / reload | all of the above, `normalize_loaded_receipt` | `push_entry_to_receipt` |
| Web | `TurnMemoryDetails.tsx` | host receipt; log lines are dropped once a receipt exists and no producer puts `turnMemory` on rows, so local and remote do not double count |

## Decision

`Recalled` and `Provided` entries are keyed by memory file (path or source without the `#L<line>` anchor;
scope is a producer label, paths are root relative). A repeat merges into the first entry: it fills an
empty excerpt only when both carry the same `memory_id`, never moves an id, and adds its id to
`recalled_ids`. Reload replays entries through the same path and keeps persisted `recalled_ids` /
`written_ids`, so old inflated receipts collapse and merged chunk ids stay scrubbable. Read, Write and
Forgotten entries are unchanged. No wire or enum change; the web is unchanged.

## Verification

- Red first on the base: `repeated_searches_and_recall_collapse_to_unique_memories` 54 vs 14, `reload_collapses_inflated_persisted_receipts` 40 vs 8.
- `cargo test -p goat2-host-memory` 211 passed; `cargo clippy -p goat2-host-memory --all-targets -- -D warnings` clean; `cargo fmt --all --check` clean; `pnpm check:ratchets` pass.
- A gate (gpt-6.1-terra high): round 1 FAIL (merged chunk ids lost on reload), round 2 FAIL (id-less search text filling an entry under another id); both fixed with tests `merged_chunk_ids_survive_reload_and_scrub_exactly` and `search_text_never_takes_a_later_chunk_id`.
- NOT RUN: web tests (no web change), `cargo test -p goat2-host`.

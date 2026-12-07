# Memory v2.5 Phase 2 core: topic routing, page families, frontmatter search lane

## Goal
Dreaming stops piling every non-project, non-URL fact into `concepts/general.md`; semantic pages
stay bounded (6,000-character `## Current`, 10 main-page history entries) without losing a line;
`memory.search` ranks a page first when queried by its frontmatter `title`, alias or tag. Existing
`projects/<uuid>.md`, `threads/<id>.md` and `concepts/general.md` keep loading, searching and
updating unchanged.

## Baseline & audit
- Baseline `4e4150eea7a` (goat2), branch `goat2_mem_v25_p2_core`; builds on Phase 1 (`fb6fe139a9c`).
- Inferred from code: `topic_path_for_episodic` (`crates/goat2-host-memory/src/memory/dream.rs`)
  ended in an unconditional `concepts/general.md`; `consolidate_topic_page` only ever appended;
  chunking never indexes frontmatter (`crates/goat2-memory/src/chunker.rs`).
- Terra (gpt-6.1-terra xhigh) plan audit: REVISE with 4 P1: device-local `.archive/` would break
  synced history, search, forget and revert; family writes need crash and concurrency safety; a
  correction worded differently could land on another domain page; forget missed members. Folded in
  as below (history page is a synced logical page instead of `.archive/`, ordered family commits,
  fact-key lookup before domain routing, family-aware forget).

## Decisions
- **Routing** (`dream/topic_routing.rs`): project key and URL hostname rules unchanged; then the
  concept page already holding a claim with the same fact key (or same subject for a correction),
  legacy `concepts/general.md` included, so corrections supersede in place; then a deterministic
  keyword domain table (`workflow`, `testing`, `security`, `tooling`, `agents`, `ui`;
  whole ASCII words, Hangul substrings) to `concepts/<sanitize_label_slug(domain)>.md`; else
  `concepts/inbox.md`. `general.md` is never moved or deleted. Routing stays per entry.
- **Page families** (`crates/goat2-memory/src/parts.rs`): `<dir>/<stem>/part-<n>.md` (n >= 2) and
  `<dir>/<stem>/history.md` for projects, machines, companies, concepts, agent, people and sites.
  Members inherit their parent's kind and sync flag (`projects/local-*` members stay local), are
  listed, searched, snapshotted, scrubbed by forget (a page-scoped sentence/id/source selector
  reaches all members, also when a delayed remote Put of a member arrives; forgetting a whole page
  issues one independently stamped whole-path tombstone per member existing at that moment, so
  nothing moved into a member survives and each member keeps the normal per-path causal checks
  against delayed Puts, snapshots and newer writes) and written through the normal store,
  so history and revert record them; reverting any member of a run reverts the whole family.
  `threads/` never has members: `classify_path` refuses `threads/<id>/...`, and
  `access.rs` already refuses every nested path of another thread.
- **Consolidation** (`dream/page_family.rs`): the family is merged into one virtual page (part
  claims into `## Current`, older history first; only exact crash copies, same comment and same
  bullet, are dropped), consolidated and gated by the
  unchanged claim-level gate as one page, then split: claims stay in the file that held them, new
  claims fill main up to 6,000 chars, then the last part or a new one (a first split fills main in
  order); main keeps the latest 10 history entries, older ones go to the history page (up to 48 KiB
  of entries; beyond that they stay on main instead of failing writes). A self-check
  refuses any layout that drops a line. A member with a hand-written section (or prose before
  `## Current`) makes the family single-page, as before.
- **Commit safety**: members commit in an order where every file receiving lines precedes the file
  losing them (history page, then parts before main on a first split, main before parts otherwise),
  through `MemoryService::write_family_v2`: one store-locked call checks every member's hash before
  the first write (no sync apply, edit, forget or revert can land between members), re-reads every
  member it already wrote from disk right before each further write (an external editor that changed
  a receiver stops the family before the source loses lines), and stops at the first write error.
  The remaining window between that re-read and the write is the same check-then-write window every
  single-page dream write already has. Crash recovery rolls a family forward through the same call (manifest entries
  carry `family` and `allowShrink`, `serde(default)` for old manifests). Any prefix leaves exact
  duplicates at worst, which the next merge drops; the main path stays skipped so the entries are
  retried, and episodic retention prunes nothing in a run that left any entry unconsumed.
- **Search** (`crates/goat2-memory/src/search_meta.rs`): frontmatter `title`, `aliases`/`alias`,
  `tags`/`tag` (scalar, comma, flow or block lists) graded exact name 3.0x, all tokens in one name
  2.0x, tag 1.5x, one name token 1.3x (members half the extra). A metadata lane joins RRF (weight
  1.4) over scanned, eligible, non-episodic pages only; a matched page whose chunks missed every lane
  is represented by its first non-History chunk. Project-scoped filters accept the project's members.

## Verification
- Red on baseline code (tests copied onto `4e4150eea7a` sources), green on the branch:
  `dream::family_tests` `oversized_page_rolls_into_part_pages_and_corrections_reach_them`,
  `history_beyond_ten_entries_moves_to_the_history_page`,
  `unclassified_facts_go_to_the_inbox_and_legacy_general_facts_stay_put`,
  `a_hand_edited_part_still_consolidates_and_a_foreign_section_is_left_alone`;
  `tests/page_family_store.rs` (all 4, including `a_page_name_or_alias_ranks_its_semantic_page_first`
  and `members_inherit_kind_and_sync_and_threads_have_none`).
- Terra round 1 on `89af09172b7`: REVISE, 5 P1 (whole-page forget causality, receiver edited
  between member writes, member-filtered revert, lossy dedupe before the gate, retention pruning
  skipped entries) and P2 (64 KiB history page). Fixed as described above; red without the fix and
  green with it: `reverting_one_member_of_a_split_reverts_the_whole_family`,
  `a_skipped_page_keeps_its_expired_episodic_shard`; new green:
  `a_family_write_checks_every_member_before_writing_any`, `merging_drops_only_exact_crash_copies`,
  the delayed member Put case in `forget_reaches_part_and_history_pages`.
- Terra round 2 on `7ad752d933a`: REVISE, 2 P1 (exact-path whole-page forget left moved contents
  in members; the store lock does not fence external editors between member writes) and P2
  (history overflow accumulates on main). Fixed after the final round (no round 3 by the two-round
  rule), each red without the fix and green with it: `forget_reaches_part_and_history_pages`
  (whole-page forget removes members with their own tombstones; an older delayed member Put stays
  forgotten, a newer one lands) and `an_external_edit_to_a_written_receiver_stops_the_family`.
  P2 fixes forward: segment the history page once it fills (`history-2.md`).
- New green: `an_interrupted_family_commit_heals_without_loss`,
  `access::tests::nested_thread_paths_never_reach_another_threads_memory`, `parts`, `search_meta`
  and `topic_routing` unit tests. Four Phase 1 demotion tests now expect `concepts/inbox.md`.
- `cargo test -p goat2-memory -p goat2-host-memory --no-fail-fast` all green;
  `cargo clippy -p goat2-memory -p goat2-host-memory --tests -- -D warnings` clean (also fixes the
  `while_let_loop` in `first_url_host`); `cargo fmt --all --check` clean; `check-layers` ok.
- `pnpm check:ratchets`: `rust-file-lines-over-1000` is 251/250 on baseline `4e4150eea7a` itself and
  unchanged by this branch (no touched file crosses 1000; new files are 242-673 lines).
- NOT RUN: macOS post-merge run, live packaged-app check, two-device sync of member pages (covered
  by snapshot inclusion and classification only), 50-run load proof (no child-process tests added).

## Open
- History segments past the 48 KiB history page (Terra round 2 P2).
- Hand-maintained `TAXONOMY.md` could extend the domain table later.
- Settings tree shows members as separate files (UI lane `MEM-V25-P2-UI`).


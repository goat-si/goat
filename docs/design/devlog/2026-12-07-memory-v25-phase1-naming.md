# Memory v2.5 Phase 1: human labels, Unicode fact keys, sites/ by hostname, search diversity

## Goal
Settings > Memory shows names (project, thread title, bot, page title) instead of
`projects/<uuid>.md`; Korean facts keep distinct keys instead of `fact:------`; only real URLs
route to `sites/<hostname>.md`; one episodic day no longer fills the top of `memory.search` and
the generated `# Episodic Memory (date)` line no longer ranks first. Lossless: no file moves.

## Baseline & Audit Evidence
- Baseline `4351cfd546` (goat2), branch `goat2_mem_v25_phase1_naming`.
- Inferred from code: `crates/goat2-memory/src/paths.rs:524` `sanitize_slug` maps every non-ASCII
  char to `-`; `crates/goat2-host-memory/src/memory/dream.rs:5581` routed any bullet containing
  `http(s)://` or `portal` to `sites/<subject>.md`; `crates/goat2-memory/src/search.rs`
  `run_hybrid_search_v2` had no per-file cap and `Episodic` weight 0.85.
- Terra (gpt-6.1-terra xhigh) plan audit: 3 P1 (legacy `------` keys would leave stale claims,
  legacy `sites/<subject>.md` pages would split, slugs must pass `validate_slug`), 2 P2 (project
  slug collisions, informative headings). All folded into the build below.

## Decisions
- `sanitize_slug` stays byte-identical: it names device shards, `projects/<key>.md`,
  `threads/<id>.md`, `bots/<id>/` (a project key `/Users/x/repo` maps to `-Users-x-repo`), so any
  change re-routes existing files. New `sanitize_label_slug` (NFC, Unicode letters/digits, `-`
  runs collapsed, ends trimmed, 120-byte cap, validated by `validate_slug`, `h-<sha256>` fallback
  for Windows device names) is used for fact keys and hostname pages.
- Legacy auto-derived keys (`existing.key == sanitize_slug(subject)`) are re-derived from the
  claim text, so a new claim supersedes only the claim with the same subject; hand-written keys
  match exactly.
- `sites/` routing: the first parseable `http(s)` URL with a domain (IPs excluded, `www.` and port
  dropped, IDNA punycode) across the entry's bullets; project scope still wins. An existing legacy
  `sites/<subject>.md` page keeps receiving that subject (no split, no move).
- Search: `Episodic` weight 0.70; chunks whose only lexical match is a generated heading
  (`# Episodic Memory (date)`, bare date, `# Memory`/`# Bot Memory`/`# User Preferences`/
  `# Taxonomy`) and lack semantic support get x0.25; soft per-file cap of 3 before overflow (one-file
  queries keep recall; truncation still reports `ResultCap`).
- Labels: `MemoryFileEntry.title/subtitle/summary` (optional). The store derives them from content
  (`crates/goat2-memory/src/labels.rs`); the host overlays project names (ambiguous slugs left
  unlabeled), thread titles and bot names through `MemoryLabelResolver`
  (`crates/goat2-host-memory/src/memory/labels.rs`), wired in `crates/goat2-host-core/src/core/mod.rs`
  (coordinator-approved exception to file ownership). The web tree shows the title first, file name
  as second line, full path + summary as tooltip.

## Verification
- Red on baseline code, green on the branch: `dream::tests::korean_facts_get_distinct_unicode_fact_keys`,
  `legacy_dash_keys_supersede_only_the_same_korean_subject`, `l1_demotion_routes_site_facts_to_site_history`
  (hostname page), `l1_demotion_sends_portal_mentions_without_url_to_concepts`; `tests/search_quality_v25.rs`
  `one_episodic_day_no_longer_monopolizes_the_top_results`, `episodic_title_heading_alone_is_not_a_top_hit`.
- Terra round 1 on `7fb1c8907b`: P1 (URL offsets from a Unicode-lowercased copy could panic on
  `İ`) and P2 (multiline comments leaked into summaries), fixed in `8821575d93`; the `İ` case
  panics on the old function and passes now. Terra round 2: APPROVE.
- Observed on `8821575d93`: `cargo test -p goat2-memory -p goat2-host-memory -p goat2-contracts
  --no-fail-fast` 936 passed, 1 failed: `goat2-contracts` `roundtrip::canonical_and_derived_round_trip_and_validate`
  (fixture roots 256 vs codegen roots 258), which fails the same way on baseline `4351cfd546`.
  `cargo check -p goat2-host-core`, `cargo fmt --check` on the touched crates, `@goat2/web` vitest
  `src/settings/memory` 57/57, `pnpm --filter @goat2/web typecheck`, `pnpm check:ratchets` (exit 0).
- NOT RUN: `cargo test -p goat2-host-core` (only the resolver wiring changed there; it compiles),
  clippy, the macOS post-merge run, a live packaged-app check of the Settings tree.

## Open
- Phase 2 (renaming/moving existing degenerate files) is out of scope.

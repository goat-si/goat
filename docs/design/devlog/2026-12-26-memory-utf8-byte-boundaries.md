# 2026-12-26: Memory byte slices on Korean, CJK and emoji text

Work class C2. Base `2b747c0bf5`. Branch `fix/memory-search-utf8-char-boundary`.

## The production panic

`memory.search` failed twice with `memory worker failed: ... start byte index 10 is not a char boundary`, on a
`- [ ] **데스크...` checkbox line and on a `- [Thread: 게임엔진 ...](thread:...)` link line.

The slice was `&after_open[10..11]` in `extract_bullet_bracket_date` (`crates/goat2-memory/src/chunker.rs`), which looks for
the `]` of a `- [YYYY-MM-DD]` prefix. `024fccb30c` (#7424, issue #7394) already replaced it. Nightlies
`20261226.3` and `20261226.4` contain that commit, `20261226.1` and `20261226.2` do not. This change adds the two production
lines as tests and fixes the slices of the same kind that were left.

## Audit

Every range index, `truncate`, `split_at`, `drain` and `replace_range` on text in `crates/goat2-memory`,
`crates/goat2-host-memory` and `crates/goat2-host-search` was read. Four were unsafe:

| Place | Input that broke it | Now |
|---|---|---|
| `recall/render.rs` `extract_attr` | `observed:` or `superseded:` followed by Korean text, in turn recall | `get(..10)`, no date |
| `episodic.rs` `format_markdown_entry` | an entry time from a peer or a hand-edited shard | `get(..10)`, the shard date |
| `bot/notes.rs` `note_line` | a day that is not ASCII | `floor_char_boundary(10)` |
| `dream/l1_plan.rs` `append_demoted_bullets_to_l2_content` | a CRLF page: offsets counted one byte per line end | `split_inclusive` offsets |

The CRLF case also put the archived bullet in the wrong place on ASCII pages. The remaining ranges use offsets from
`find`, `char_indices` or a regex on the same string, sit next to an ASCII byte that was checked, or index bytes and
`char` slices. `crates/goat2-host-search` needed no change.

## Proof

- Chunker from `024fccb30c^` with the new tests: `the_production_checkbox_line_is_searchable` and
  `the_production_thread_link_line_is_searchable` panic at `chunker.rs:388:19` with the production messages
  (`'스' (bytes 8..11)`, `'게' (bytes 8..11)`). Both pass on the base commit.
- Base commit with the new tests: the two episodic tests, the two recall tests, the bot-note test and the CRLF test
  fail. All pass with the fix.
- Linux, with the fix: `cargo test -p goat2-memory -p goat2-host-memory`, `cargo clippy` on both crates with
  `--all-targets -- -D warnings`, `cargo fmt --all -- --check` and `scripts/check-discipline.ts` pass.
- Independent read-only review (`gpt-6.1-terra`, `xhigh`): PASS, no P0 or P1. Its one P3 asked for the lines below.

NOT RUN: macOS and Windows builds and tests.
NOT RUN: a packaged app or a live host with these pages.
NOT RUN: `cargo test -p goat2-host-search` (read in the audit, not changed).

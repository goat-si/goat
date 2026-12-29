# Memory: index guards and the status file count

Follow-up to `2026-12-29` Wave 4 memory work merged as `6106c3b4856d` (#7743). Scope: `crates/goat2-memory`.

## Problem

1. A page edited outside GOAT with a secret or a forgotten sentence was refused by the per-file path
   (`record_external_change_with_history`), and then copied into `.index/fts.sqlite` and the vectors by the
   refresh that follows, because `load_searchable_docs` applies no such check. The same held for the full
   rebuild and for the single-file reindex helpers.
2. `status_snapshot` called `list_files` for a number, which reads, hashes and labels every page.

## Decisions

- `index_guard.rs` applies the rules of a write through GOAT (`scan_for_secrets`, `check_anti_resurrection`)
  to every page copied into either index. Notes in daily logs are also checked one by one by their own path,
  id and source, as the purge does. A refused page is left out whole; for shared daily logs that is the day.
- A refused outside edit of a page drops its text rows and vectors at once. Daily logs cannot be edited that
  way, so theirs go with the next refresh. A refresh or rebuild also removes the vectors of refused pages itself.
- **Exact search is unchanged.** It reads the person's own files, so it still finds a page the indexes leave out.
- Pages over the size cap are still indexed by a refresh, as before. That was not part of this change.
- A sentence forgotten without a path keeps every matching page out of the indexes, also pages of other
  threads that the forget itself did not touch. Writes already followed that rule.
- Verdicts are remembered in memory per page revision. A refresh checks changed pages, and newly forgotten
  items on the rest. Removing or changing a forgotten item checks every page again. Verdicts are not stored on
  disk: a stored one would outlive a change of the secret rules.
- The sentence matcher splits a page once and compares raw digests. A test compares it with the first version.
  For several stored hashes it checks 3-word windows only, the only kind `compute_salted_shingles` produces then.
- `list_files` and the count share one walk (`page_paths`), and both refuse symlinks. The count differs only for
  a page or daily log that exists but cannot be read, or a directory named like one: the list fails, the count does not.
- The daily-log sample in `tests/index_refresh.rs` was not parsed as an entry, so those cases compared empty
  days. It now uses the real log writer.

## Measurements

`index_guard_bench`, opt-level 2, pages of 8 KB, 10 forgotten sentences, on a shared 4-core Linux host. Before
and after ran in turns, three runs each; medians.

| Step | 1,000 before | 1,000 after | 124 before | 124 after |
|---|---|---|---|---|
| status snapshot | 56 ms, 8 MB read | 11 ms, 7 KB read | 6 ms, 1 MB read | 2 ms, 7 KB read |
| refresh, 1 page edited | 921 ms | 927 ms | 178 ms | 169 ms |
| refresh, nothing edited | 884 ms | 1,017 ms | 100 ms | 97 ms |
| collect vector chunks | 216 ms | 252 ms | 24 ms | 24 ms |
| refresh after one more forgotten sentence | 789 ms | 1,659 ms | 134 ms | 179 ms |
| first build | 2,733 ms | 6,640 ms | 364 ms | 889 ms |
| first refresh after a restart | 723 ms | 4,508 ms | 91 ms | 581 ms |

The last two rows are the price of the guard: the first pass after a start checks every page, under the store
lock, and grows with pages times forgotten sentences. Checking every page on every refresh with the old matcher
would have cost about 77 s for 1,000 pages.

## Review

Independent review of `80cd6bd2`: pass, no P0 or P1, five P2, four P3. Fixed after it, each with a test that failed first:
forgotten daily-log notes, forgotten pages with Windows line endings, vectors left behind when no vector build
follows, and symlinked daily logs in the count. The fixes themselves had no second review.

Open, in `goat2-host-memory` or the status contract:

- No text refresh runs at host start, so rows indexed before this change stay until the next outside edit or rebuild.
- The first pass holds the store lock. Checking outside the lock would keep turn recall working meanwhile.
- Nothing tells the person that a page was left out of the indexes.

## Checks

- `cargo test -p goat2-memory`: all passed. `cargo test -p goat2-host-memory`: 471 passed, 1 ignored.
- Clippy with `-D warnings` on both crates, `cargo fmt --check`, layer check and ratchets: passed.
- NOT RUN: macOS and Windows, the workspace test suite, a live host with the real embedding model.

# Q9 two-character CJK message search

At base `64f9025ecf9`, a finished message could disappear from search when 20,000 newer unrelated messages arrived. In `crates/goat2-host-search/src/search/rules.rs:255`, a searchable two-character token disabled the trigram lookup for the entire query. In `query.rs:416–430`, the resulting SQL used a rowid cutoff over the newest 20,000 indexed messages before applying substring tests. This affected compound searches such as `검색 kestrel` too.

## GOAT 1 comparison

At the pinned GOAT 1 revision, `apps/server/src/orchestration-v2/ThreadSearch.ts:163–180` selects the trigram path only when every long token is at least three characters. Lines 245–257 bound its fallback scan. For the best message within a thread, lines 621–624 compare match quality, then prefer a user message, then the newest timestamp. The MCP candidate list at line 768 sorts by thread update time. The GOAT 2 ranking code at base `search/query.rs:66–74, 120–137, 207–219` uses the same within-thread priorities and preserves its existing thread recency tie-breaks. GOAT 1's palette also weighs picks and opens at lines 660–685. The Part 5 host search contract orders threads by update time. [Pinned GOAT 1 source](https://github.com/goat-si/goat/blob/916b5ccc1b2b6d4ecd991ab1573172bab8fb1cc4/apps/server/src/orchestration-v2/ThreadSearch.ts#L621-L624)

## Index and upgrade

Cache schema 6 adds a contentless FTS5 table keyed by message rowid. Its terms encode distinct adjacent character pairs containing Hangul, Han or kana from the existing search grammar. Input delivery and finished assistant messages update both indexes in one transaction. Thread deletion, replacement and rebuild remove the corresponding postings. A mixed query intersects the pair and trigram postings in descending rowid order. Eligibility filters precede the CJK candidate limit of 10,000. The existing matcher and snippet builder handle the returned candidates. The query reads SQLite and has no thread-store reader.

Opening a schema 5 cache creates the pair table in place. After the first cards frame, the pressure-aware worker reads cached message rows in rowid order. Each write transaction handles up to 256 rows and yields after the first row that brings its text total to 1 MiB. The transaction commits its cursor with the postings. A restart resumes at the next row, and new messages can be found while older rows are still being indexed. Results report incomplete until both the pair index and thread backfill are complete.

## Measurements

On a four-CPU Linux x86-64 lane machine with Rust 1.95.0, the six old-message queries went from zero hits to the expected message ID on every run. Each fixture had 10,000 threads and 30,000 finished messages. The only occurrences were in the oldest three rows. The table gives median and maximum `SearchIndex::search` latency in milliseconds over five optimized runs, each with a freshly built fixture. Baseline was `64f9025ecf9` with the regression test added.

| Query | Expected message | Baseline median / max (0 hits) | Indexed median / max (1 hit) |
|---|---|---:|---:|
| 검색 | m0 | 21.99 / 22.10 | 13.15 / 13.24 |
| 部署 | m1 | 19.89 / 20.22 | 12.36 / 12.51 |
| かな | m2 | 20.09 / 20.29 | 12.36 / 12.57 |
| 검색 kestrel | m0 | 20.15 / 20.34 | 12.78 / 12.89 |
| 部署 kestrel | m1 | 20.16 / 20.53 | 12.54 / 12.74 |
| かな kestrel | m2 | 20.22 / 20.39 | 12.42 / 12.58 |

The existing seeded benchmark indexed 20 messages per thread across 10,000 threads, then ran each of ten queries five times. Its slowest call took **47.3 ms before and 106.5 ms after**, below the 300 ms budget on both runs. A separate post-change query combining a common Korean pair with an old, rare trigram term found its one expected thread in **88.5 ms**. The main SQLite file grew from 296 to 330 MB. Cache construction took 15.7 s before and 23.1 s after. The lane also ran verification jobs during the post-change benchmark, so these wall-clock differences include variation in CPU load.

To reproduce, run the historical regression and then the larger benchmark.

```sh
scripts/disk-preflight.sh
cargo test --locked --release -p goat2-host-search cjk_old_corpus -- --nocapture
cargo test --locked --release -p goat2-host-search bench_10k_threads -- --ignored --nocapture
```

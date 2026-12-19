# Native iOS Threads: pass 15 read fixes

Lane S3, branch `goat2_nt_ios_s3i_threads_pass15`, stacked on #6728 (`fcff682322`) until it lands.

## Rows

| Row | Red | Fix | RN source |
|---|---|---|---|
| P15C-01 a Woke dismiss without a wake time visits nothing | 74f3831fa4 | 522d4e2afc | thread-list-v2-items.tsx:562-563 |
| A new preview client never inherits a freed client's list state | c6a81251f8 | 0b91c146a8 | (shell lane finding) |
| P15C-02 Priority reads visit at the latest wake of any shown row | 5895e76845 | 3910419a9d | thread-list-v2-priority-header.tsx:49-59 |

- P15C-01: RN's `handleAcknowledgeWoke` returns when `wokeAt` is null. Native did the same visit with `visitedAt` nil
  (now), which also read any later completion. The Woke label stays tappable, as RN's pressable does.
- `PreviewThreadListState` was keyed by `ObjectIdentifier(client)`. A freed client's address is reused, and the P15C-01
  test first failed for that reason (it saw an earlier test's visit). Entries now hold their client weakly, a mismatch
  makes a new state, and dead entries are pruned. The red test frees and allocates clients for twenty rounds; a
  reuse showed up in 19 or 20 of them per run before the fix. It skips only if the allocator never reuses an address.
- P15C-02: the visit time is the latest wake still ahead of now over every row the Priority header shows, as RN's
  `run` loops over all `rows`, not only the marked ones.

## Verification


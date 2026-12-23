# SN-R2a: one set of rules for opening a thread on a phone

## Goal

A phone shows saved messages that belong to the thread, asks for no more than the connection can carry, and never shows
lines of a rewritten log under new ones. iOS and Android follow the same Rust rules instead of one copy each.

## Baseline & Audit Evidence

Baseline `2f3c2e15df` (2026-12-23). Work items are Section 5 and 6 of the audit PARITY_2625_D5, plus CT-26 and I-13 (links in
sent messages), added by the coordinator while the work ran.

Read in code at the baseline:

- The saved row had no log epoch, the budget was 24 threads and 3 MiB, and a read did not change the eviction order
  (`crates/goat2-client-cache/src/model.rs`, `store.rs`).
- A log only grows within an epoch. A cursor of another epoch or past the end is reset
  (`crates/goat2-host-ws/src/ws/replay.rs`, `replay_once`). `read_page` returns the lines of every branch, so switching a branch
  does not invalidate saved lines (`crates/goat2-thread-store/src/store/read.rs`).
- A missing thread has no error code of its own: `store_error` with the text `thread <id> does not exist`
  (`crates/goat2-thread-store/src/error.rs`).
- `page` replies do not name their epoch yet. That is SN-H3a.

## Decisions

| Decision | Why |
|---|---|
| `epoch`, `minSeq` and `maxSeq` are top-level fields of the saved JSON, `savedAtMs` stays first | No SQLite version change. Released Android versions find the time only at the start. The epoch has the same place as in the planned host reply |
| The range is read from the lines, the stored fields only help other readers | An older app version can add lines without updating them |
| Without an epoch on both sides, saved lines stay only below a line both pages share | A shared line proves everything before it, because a log only grows |
| Pages that only touch, with no epoch, replace each other. iOS joins them today | Nothing proves that they are one log. The host can send the lines again |
| The limit of 24 threads became 256 | The byte budget is the real limit. 256 only bounds the rows when pages are tiny |
| A page over 256 KiB loses its oldest content, rows that are not a page stay as they are | React Native saves another shape (`{cursor, state}`) in the same table |
| A read queues the refresh of its place and does not wait. Speculative reads do not count | A prefetch is not a use, and a read must not wait for a write |
| A page is written only over the row it was joined with, else the join starts again | Two saves of one thread can overlap |
| A missing thread counts as deleted only when the error names the requested id | A fork can fail because of a thread it came from |
| Bytes are counted below the WebSocket | One frame can take many seconds on a slow connection |
| An app link in a message opens only places in the app. Pairing, approval, sign-in, account deletion and unknown routes stay blocked | Message text can come from an agent or another person. Approved by the coordinator |

All tier sizes and thresholds are the proposals of the audit. Nobody measured them on phones.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_rust_sn_r2a_unify` | Rust-SN-R2a-Unify | this entry | see the pull request |

## Verification Proofs

VERIFICATION_PLACEHOLDER

## Open Gaps

1. No app calls the new functions yet. The adapter lanes (SN-I3, SN-A3) need a rebuilt native library, and on Android a
   direct file, a stub file and a Gradle export entry per call.
2. Without SN-H3a on the host, pages carry no epoch, so joins rely on a shared line.
3. iOS drops every `goat2://` tap in `ThreadInlineMarkdownRenderer.resolveOpenURL`, and Android's
   `isOpenableMarkdownHref` has to accept the thread id Rust reads from `thread:`. Both need a small change in the apps.
4. A bare `goat2://` link without Markdown brackets is still plain text, because the autolinker does not look for it.
5. The comment on `save_thread_baseline` (`crates/goat2-client-ffi/src/cache.rs`) still says 24 threads and 3 MiB. Changing it
   may change the UniFFI checksum of an exported method, so it was left alone.

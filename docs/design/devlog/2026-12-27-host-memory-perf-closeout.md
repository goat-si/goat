# Host and memory performance closeout

## Goal
Turning semantic search off always ends in "off", an edit made outside GOAT updates only the changed rows of the text
search index, and the remaining host idle loops and caches have a bound. Class C3 (persisted index, worker lifecycle).

## Baseline & Audit Evidence
Baseline `origin/goat2` c1a0d191f8 (2026-12-27).

Read in the code at the baseline:
- `crates/goat2-host-memory/src/memory/model_manager.rs` `prewarm` publishes `ready_warm` after it releases the embedder
  lock. `set_enabled(false)` can run completely in between. `unload`, `record_semantic_failure` and the idle reaper have the
  mirrored gap.
- `crates/goat2-host-memory/src/memory/service/background.rs` `handle_external_fs_changes` writes each changed file into the
  FTS index and then calls `rebuild_index`, which deletes `fts.sqlite` and inserts every document again.
- Remote WebSocket frames are already compressed with negotiated zstd: `client_ws.zstd/1` for phones and browsers,
  `peer_ws.zstd/1` on `/mesh/thread`. The locked tungstenite 0.28 and 0.29 have no `permessage-deflate` extension.

## Decisions
1. **Model state.** A load, an unload, the idle reaper and the failure path change the loaded flag and the state while they
   hold the embedder. Download reports and the retry after a failed backend must not wait for a load, so they decide
   from the current flags in the step that publishes. Two toggles cannot interleave. The watch channel is the only
   status store, so subscribers see the changes in order.
   Found with it and fixed: memory pressure during a load now unloads the model after the load; a repeated enable no
   longer reports a warm model as unloaded; a model whose files are gone is really unloaded; the Unload action and the
   failure path no longer wait for the embedder on a Tokio worker.
2. **Text index.** An edit made outside GOAT compares the index with the files and writes the difference
   (`MemoryStore::refresh_index`). It compares every file, because the old rebuild also repaired edits made while the
   host was off, and it compares the stored text itself, not only the revision.
   A rebuild remains for the Rebuild action, for a missing, unreadable or not-ready index, for damage that SQLite or the
   FTS5 integrity check reports, and for a peer's sync snapshot, which can carry a permanent forget: a new file keeps
   none of the old text.
   One more case comes from the measurement below: when more than 8 texts and more than one in 20 must be replaced, a
   rebuild costs less, because the secure delete takes each old text out of the terms in place.
3. **Integrity check on every refresh.** It costs about 20 ms per MB of text and writes nothing. Without it, a damaged
   term index with intact rows would stay until someone presses Rebuild, which the old code repaired by accident.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `perf/mem-sweep-w3-host-memory` | perf-mem-sweep w3 | this entry | in progress (2026-12-27) |

## Verification Proofs
Model state (`state_order_tests.rs`, 7 tests): on the old code 6 of 7 failed; the reported race ended as `ready_warm` with
93,323,264 bytes after the switch. The seventh (order of watch updates) depends on timing and passed there too. After the
fix all pass, 50 of 50 runs.

Text index, `cargo run -p goat2-memory --example fts_refresh_bench --release` (Linux, 16 cores under load, 8 KiB per file,
written bytes from `/proc/self/io`):

| Case | 124 files | 1,000 files |
|---|---|---|
| 1 file edited, rebuild (before) | 187 ms, 16.2 MB | 1,204 ms, 131.7 MB |
| 1 file edited, refresh (after) | 41 ms, 0.13 MB | 220 ms, 0.16 MB |
| nothing edited, refresh | 26 ms, 0 | 190 ms, 0 |
| 10% edited, row by row (now a rebuild) | 271 ms, 7.7 MB | 2,797 ms, 81.2 MB |

`an_external_edit_embeds_and_indexes_only_that_file` failed on the old code: the outside edit replaced the database file.
`tests/index_refresh.rs` compares a refresh with a rebuild row by row for 12 kinds of change.

## Open Gaps
In progress.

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
2. An external edit compares the index with the files and writes the difference. The old rebuild also repaired edits made
   while the host was off, so the comparison covers every file.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `perf/mem-sweep-w3-host-memory` | perf-mem-sweep w3 | this entry | in progress (2026-12-27) |

## Verification Proofs
Model state (`state_order_tests.rs`, 7 tests): on the old code 6 of 7 failed; the reported race ended as `ready_warm` with
93,323,264 bytes after the switch. The seventh (order of watch updates) depends on timing and passed there too. After the
fix all pass, 50 of 50 runs.

## Open Gaps
In progress.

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
- Remote WebSocket frames were already compressed with negotiated zstd in two places: `client_ws.zstd/1` for phones and
  browsers, `peer_ws.zstd/1` on `/mesh/thread`. Two gaps: this computer's own window negotiated `client_ws.zstd/1` too,
  and `/mesh/cards` sent plain text (row 27 of the wire budget).
- The locked tungstenite 0.28 and 0.29 have no `permessage-deflate` extension.
- Two read-only audits (gpt-6.1-terra xhigh) listed the fixed-interval loops and the maps without a bound. Each finding was
  read again in the code before a change.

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
   Another writer, a full disk or any other error that does not show damage never rebuilds: a rebuild deletes the
   database file, also under that writer. The same holds for the health check and for an index that was locked while the
   host opened it: the refresh opens it again. After an outside edit, a refresh that finds the index locked runs again
   after 1, 5 and 30 s, until a later edit or a shutdown.
3. **Integrity check on every refresh.** It costs about 20 ms per MB of text and writes nothing. Without it, a damaged
   term index with intact rows would stay until someone presses Rebuild, which the old code repaired by accident.

4. **`permessage-deflate` is not used.** It would need a new WebSocket stack. The negotiated zstd frames do the same job, and
   they leave out frames that carry secrets.
5. **This computer's window gets no compression.** `from_this_computer` already tells it from a client behind a proxy. A
   tunnel that adds no forwarding header still looks local and now gets plain text.
6. **`/mesh/cards` is compressed** for a peer that offers and asks for it (`peer_cards.zstd/1`). A card is about 1 KB, below
   the 2 KiB floor of `peer_ws.zstd/1`, so it uses the pinned dictionary of the phone codec. That codec moved from
   `goat2-host-ws` to `goat2-host-peer`, where both ends can use it. An older peer on either side keeps text.
   `/mesh/mux` stays as it is: it already sends status hashes and deltas.
   A compressed card that does not decode ends the connection, and that link asks for text from then on. Otherwise the
   replay of the same card would end every new connection.
7. **Idle channel loops.** The managed outbox worker backs off to 30 s, and stops renewing leases, only on a host with no
   managed connection and nothing pending. The sidecar loop rests without a slot and without unread replies. A new
   connection, a new slot, an enqueued reply and the end of a sign-in wake them. An unfinished sign-in holds back only the
   wake of its own connection.
8. **Remembered diff ranges** have a bound over all threads (200,000 paths, about 20 MB), least recently used first. The patch
   of an evicted range asks for the list again, as it does after a host restart. The checkpoint lock tables drop locks
   nobody holds.
9. **Left as they are.** The 5 s recheck of thread event routines: a routine written without the hook could miss a request
   that opens and closes in between. `read_refreshes`, `private_cells`, `seals_ended`, the proactive `seen` map and the
   receipt `loaded_threads` set: about 100 bytes per thread, and an early removal can break ordering or privacy or bring a
   cleared receipt back. The 15-minute cold storage and auto-pull passes, the 30 s remote cancel retry (an empty map
   lookup) and the 5-minute memory sync.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `perf/mem-sweep-w3-host-memory` | perf-mem-sweep w3 | this entry | ready to land (2026-12-27) |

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

Remote compression and idle work:

| Measurement | Before | After |
|---|---|---|
| `/mesh/cards`, 140 cards (wire budget row 27) | 136,086 B | 46,606 B |
| Local window, one 3.2 MB page (Node 26, same machine) | 4.3 ms to compress, 7.9 ms to decode | none |
| Managed outbox passes in an idle hour without managed connections | 1,800 | at most 121 |
| Sidecar retry passes in an idle hour without slots | 720 | 0 |
| Lists of 1,000 paths kept for 1,000 threads | all | at most 200,000 paths |

The two idle tests failed on the old code with the numbers in the table (paused clock).

Final review (gpt-6.1-terra xhigh, 1c3e740c8d): 0 P0, 0 P1, 3 P2. All three are fixed: a locked index was rebuilt, one
sign-in held back the wake of every connection, and a bad compressed card came back on every new connection. The four
tests for them (`refresh_tests.rs` two, `managed_slack_tests.rs`, `remote_links_tests.rs`) fail without the fixes.

Second review of those fixes (gpt-6.1-terra xhigh, d9eb0d9a01): PASS, 0 P0, 0 P1, 3 P2, 1 P3. The P2 are fixed: a lock that
met the health check or the opening still led to a rebuild, the retries overlapped and outlived a shutdown, and a compressed
card that is no JSON was skipped. Their tests fail without the fixes. A retry still runs while memory is turned off, like
the first refresh after an outside edit, so the index is right when it is turned on again. The P3 stays: a wake for one
connection can repeat the acknowledgement of another sign-in in progress. The base did the same every 2 s, and the
acknowledgement is idempotent.

Gates after merging `origin/goat2` 3a8c929841: `cargo test` for the 7 changed crates (2,787 passed, 0 failed, 7 ignored),
`cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check`, `check-layers.py --manifests`,
`check-discipline.ts` (0 findings) and `check-ratchets.ts`. `crates/goat2-host-core` is unchanged.

## Open Gaps
- The items under decision 9 stay without a bound or keep their interval, for the reasons given there.
- NOT RUN: a check in the packaged app and with two real machines.

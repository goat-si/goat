# Memory embed worker: less CPU, less idle memory

## Goal
Editing one memory file embeds that file only, background embedding stays near one core instead of three or four,
and the embedding worker is gone (0 MB) two minutes after the last embedding. Search never shows an error while the
worker is cold: Exact + FTS5 answers and the worker starts again in the background. Class C3 (persisted index
metadata, one additive wire field, worker lifecycle).

## Baseline & Audit Evidence
Baseline `origin/goat2` 9aa82b7676 (2026-12-23).

Reported (coordinator, live `nightly.20261223.1`, 124 files / 1,274 chunks): a `changed_files` build embedded all
124 items / 1,274 chunks in 20.2 s at 318% CPU, and the worker then stayed `ready_warm` at 312 MB footprint (729 MB RSS).

Read in the code at the baseline:
- Full rebuild every time: `crates/goat2-host-memory/src/memory/service.rs` `rebuild_vectors_unlocked` collects every
  chunk and passes all of them to `VectorIndex::build_in_memory_batched`. `reason` only labels the build. The index
  already stores `contentSha256` (hash of the exact embedded text) for each chunk and nothing read it.
- External edits forced it: `service/background.rs` `handle_external_fs_changes` calls the same `rebuild_index` as the
  Rebuild button.
- An edit during a build discards the whole build (`mutation_epoch`), so all of it is embedded again.
- Threads: `crates/goat2-memory/src/onnx_backend.rs` used min(cores, 4) intra-op threads. The tokenizer encodes one
  text at a time, so there is no Rayon or BLAS pool to cap.
- Priority: the worker ran at the host's priority.
- Idle: the 120 s unload exists and its timer works. `MemoryService::on_session_started` ran for every engine session,
  also those that never read memory, and it both reset the idle clock and started a cold worker.

Observed now on a second Mac (process id, age, CPU time and RSS only, every 10 s): a worker started, used 0.37 s of CPU
to load and then did nothing at 558 MB. The host log holds three "embedding helper exited unexpectedly" lines: the
worker reached its own 240 s no-request limit while the host still counted it as used.
`bekko_bench`, 400 chunks, M4 Max, 4 threads: 3.5 s, about 320% CPU, so the reported spike is the thread count.
`nice 10` alone does not lower it on a quiet machine.

## Decisions
1. **Reuse by text hash.** A build copies the vector of every chunk whose `contentSha256` is in the current index and
   embeds the rest. The text holds the file path and section title, so a hash never matches across files. Deleted files
   have no chunk in the new build and drop out. Reuse needs the same format, chunker, model id, model SHA-256 and
   dimension. No format bump.
2. **Checksum of the vector file** (`vectorsSha256`, optional, in `bekko-vectors.meta.json`). The two index files are
   written one after the other, so a crash between them can pair old metadata with new vectors. A full rebuild used to
   heal that; reuse would keep it. A mismatch makes the index invalid (full rebuild). An index without the field stays
   searchable but is not reused: the first build after the update is one full build, reported as `version_bump`.
3. **The Rebuild action stays full** and reports `requested`. External edits use the incremental path.
4. **A build overtaken by an edit** keeps what it embedded and tries again, at most 3 passes. Only chunks in the new
   snapshot are copied, so a permanently forgotten file cannot come back.
5. **Status:** `items` / `chunks` count what this build embeds; new optional `reusedChunks` counts copied vectors.
6. **Threads:** 1 intra-op, 1 inter-op, no spinning (table below); `GOAT2_MEMORY_EMBED_THREADS` overrides (1 to the core
   count). A build embeds 4 chunks per request instead of 16, so a waiting search gets its turn sooner, and a search spends
   at most half its budget on embedding, so Exact + FTS5 always keep the rest. The hung-worker deadline per text grows from
   0.5 s to 2 s; with 4 texts the whole request keeps its 10 s limit.
7. **Priority:** nice +10 through the existing `goat2_engine_api::process::lower_spawned_priority` on Unix,
   `BELOW_NORMAL_PRIORITY_CLASS` on Windows. No macOS background QoS: the same worker answers search queries, which
   have a 120 ms recall deadline.
8. **Idle:** the 120 s limit stays. An engine session start no longer resets the clock or starts the worker. Turn recall
   (`TurnMemoryPrewarm`), search and file changes start it. Only an embedding or a load resets the clock, and a build with
   nothing to embed (a deleted file) does not start the worker: the model identity comes from the pinned manifest.
9. **Forget and a damaged index:** a permanent forget deletes both index files when the index cannot be loaded, because
   the entries in it cannot be removed one by one.
10. **Stale count** is cleared inside the build lock right after the commit, so two queued builds cannot clear it twice.
11. **What needs a build** is read from the files: a build runs when the index does not hold exactly the current chunks.
    The stale count alone misses an edit from before a restart. A build also checks that the worker is alive before it
    embeds and starts a new one if it died while idle. (Both from the final review.)

Thread measurement (M4 Max, `bekko_bench`, 400 chunks, nice 10, no spinning; vectors equal the baseline, cosine min
0.999999, same top 10 in the same order for 116 of 116 probes at 1 and 2 threads):

| Threads | Index | Chunks/s | Query p50 | CPU time (user) |
|---|---|---|---|---|
| 1 (chosen) | 6.5 s | 61 | 1.2 ms | 7.3 s |
| 2 | 4.1 s | 99 | 1.0 ms | 8.4 s |
| 3 | 3.4 s | 119 | 1.0 ms | 9.5 s |
| 4 (before) | 2.9 s | 138 | 1.0 ms | 10.1 s |

## Wiring
| Layer | Change | Proof |
|---|---|---|
| Contract (`goat2-contracts`, `contracts-rs`) | `MemoryVectorBuildStatus.reusedChunks?`, generated TypeScript and schemas | contract round trip; an older payload without the field still reads |
| Store and runtime (`goat2-memory`) | `ReusableVectors`, incremental build, checksum, thread cap | one edited file, a deleted file, another model, a damaged file, a thread cap test |
| Host (`goat2-host-memory`) | incremental sync, retry, build reason, worker priority, idle clock | service tests with a counting backend; real child process tests |
| Client and UI (`goat2-client`, `apps/web`, mobile) | the parser passes `reusedChunks`; the Settings line already shows `items` / `chunks`, now the embedded counts. Mobile reads only `state` and `ramBytes`, unchanged | parser test |

Out of scope: the model, the chunker, search ranking, the full FTS rebuild after an external edit, UI layout.

## Activation scenarios
- Incremental: 5 files indexed, 1 edited: the backend receives only that file's texts; the other vectors are byte-equal.
- Delete: the backend receives nothing and the file's entries are gone.
- Full: another model SHA-256, no checksum, a checksum mismatch, missing files, the Rebuild action.
- Overtaken build: a write lands from inside the embedding call; the second pass embeds only the new text.
- Idle: a real child process exits after the idle limit while sessions start; the next search returns hits without an
  error and a new process id serves the semantic lane.

## Verification Proofs
Plan audit (independent, claude-opus-5-6 high): GO-WITH-FIXES, 0 P0/P1, 6 P2, 4 P3. All ten are folded into decisions 6, 8,
9 and 10 and the build.

Final review of d3d9d59dae (independent, claude-opus-5-6 high): GO-WITH-FIXES, 0 P0/P1, 2 P2, 2 P3, all fixed (decision 11,
one test race, one wrong count here). Closure round on 72220635f1: PASS, 2 P3. One is fixed (the index comparison is now
exact and in order); the other is the first open gap below. Last check on b04a704180: PASS, no findings.

New tests: `semantic/tests.rs` (3: reuse, delete, model change, old index, damaged index, forget), `onnx_backend/tests.rs`
(2: the thread choice, and the thread count of a child process with a real ONNX session), `service/vector_build/tests.rs`
(8), `embed_helper/tests.rs` (3: nice value, idle exit and a worker killed while idle, with real child processes), one parser test, and an older payload
in the contract test. `idle_unload_followed_by_session_start_auto_reprewarms_to_ready_warm` encoded the behaviour that
decision 8 removes; it now checks that turn recall warms the model and a session start does not.

Old behaviour put back, one at a time: without reuse 4 tests fail; with external edits on the full path 1 fails; with the
session start resetting the idle clock the idle test times out.

Real worker (`goat2-host --memory-embed-worker`, dev build, installed model, M4 Max, `bekko_rss` with 1,274 chunks,
sampled every 0.5 s): full index 22.3 s and 21.8 s at about 103% CPU (4 threads before: about 320%). Worker footprint
188 MB loaded, 328 MB after the index, and no process after the unload. One edited page is a few chunks at about 60 chunks/s.

Commands on b04a704180 (base bb37e4840f), all exit 0:
- `cargo test -p goat2-memory --features semantic-onnx` (196 passed), `cargo test -p goat2-host-memory` (399 passed),
  `cargo test -p goat2-contracts`
- `cargo clippy --all-targets -- -D warnings` for `-p goat2-memory -p goat2-host-memory -p goat2-contracts`, and with
  `--features semantic-onnx` for `goat2-memory` and `goat2-host-memory`; `cargo check -p goat2-host --tests`
- `cargo fmt --all --check`, `python3 scripts/check-layers.py --manifests`, `node scripts/check-discipline.ts origin/goat2 HEAD`
  (0 findings), `pnpm check:ratchets`
- `memoryFeed.test.ts` in `packages/goat2-client` (13 passed)

Web memory tests (`src/host/memory.test.ts`, `src/settings/memory`): 153 passed in 24 files. NOT RUN: the 2 browser-mode files
there (no Playwright browser on the machine); no web file changed.
NOT RUN: Linux and Windows worker runs (nice value, `BELOW_NORMAL_PRIORITY_CLASS`). NOT RUN: the reporting Mac's live vault.
NOT RUN: `cargo test --workspace` (crate-scoped).

## Open Gaps
- Turning semantic search off in the moment a model load finishes can show `ready_warm` until the idle unload, about 2
  minutes later (older race in `model_manager.rs` `prewarm`). Next step: publish the state under the embedder lock.
- The first change after the update embeds the whole vault once, because older indexes have no checksum.
- An external edit still rebuilds the whole FTS index (SQLite only, no model).

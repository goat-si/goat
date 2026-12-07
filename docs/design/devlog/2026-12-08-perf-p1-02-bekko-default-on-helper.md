# PERF-P1-02 part 2: Bekko semantic recall on by default, ONNX in an on-demand helper process

## Goal
Bekko semantic recall stays on by default for Memory, and none of its memory stays in `goat2-host`: the ONNX
session runs in a helper process that starts when the model is needed and exits when idle, so all of it returns to
the OS. If the model or runtime is missing, slow or crashes, recall falls back to Exact / 2-char Korean + FTS5 with
no user-visible error and no hang (owner: "절대 회귀는 안된다").

## Baseline & audit evidence
Baseline `origin/goat2` 32ef773ec (2026-12-07). Observed by reading code at that commit:

- Default ON already held: `HostSettings::memory_semantic_enabled` defaults to `true`
  (`crates/goat2-contracts/src/settings.rs:454`), `semantic-onnx` is a default feature of `goat2-memory`, and
  production hosts auto-download the model (`crates/goat2-host-core/src/core/production.rs`). The explicit off
  switches stay: the setting, `GOAT2_MEMORY_AUTO_DOWNLOAD=0`, `GOAT2_OFFLINE=1`.
- The ONNX session (`ort` + `tokenizers`) ran inside `goat2-host` (`MemoryService::open` attached
  `default_onnx_backend()`). PERF-P0-01 (`docs/lanes/goat2_perf_host_memory.md`) unloads it after 180 s idle and
  trims the glibc heap, but loaded and indexing peaks stay in the host process, and ONNX Runtime allocates through
  glibc in that same process.
- Search embedded its query inside the blocking store call while holding the store mutex
  (`service.rs` `search_hybrid`), and `search.rs` already ignores an embedding error (Exact + FTS5 answer).
- GOAT 1 has no local embedder (`docs/lanes/goat2_perf_host_memory.md`), so there is nothing to lift.

## Design
- **Worker**: `goat2-host --memory-embed-worker` (early flag in `crates/goat2-host/src/main.rs`, checked before
  anything else, like `--terminal-tui`). Same binary, so the three installers ship nothing new.
  `crates/goat2-host-memory/src/memory/embed_worker.rs`: one JSON object per line, a hello line with the protocol
  version first, `load` / `embed` requests with ids. It exits on stdin EOF (at once, even mid-inference) or after
  its own idle limit (`GOAT2_EMBED_WORKER_IDLE_SECS`, a safety net).
- **Client**: `crates/goat2-host-memory/src/memory/embed_helper.rs` `HelperBekkoInferenceBackend` implements the
  existing `BekkoInferenceBackend` trait, so the model manager, index format and status are unchanged. It spawns
  only on `load`, under `spawn_guard`, with `scrub_host_runtime_env` and `CREATE_NO_WINDOW`; waits for hello before
  any request deadline starts; a writer thread owns stdin, so each request deadline covers the pipe write too. A
  worker is always killed and reaped when dropped. Unload (idle, disable, shutdown) stops it on a background thread.
- **Selection**: `goat2-host` registers `current_exe() --memory-embed-worker`; `MemoryService::open` uses the
  helper with a 120 s idle unload when one is registered, else the in-process backend (tests, tools). Kill switch:
  `GOAT2_MEMORY_EMBED_HELPER=0`.
- **Failures**: a crash, timeout or protocol break kills the worker and returns an error (Exact + FTS5). The manager
  marks a lost session `ReadyUnloaded` and the search path rewarms it in the background. Consecutive failures back
  off (first retry at once, then 30 s doubling to 1 h); the idle reaper re-arms `Error` / `FallbackFtsOnly` to
  `ReadyUnloaded` once the backend allows a retry (new trait method `can_retry_load`, default `false`, so the
  in-process backend keeps its old no-retry rule).
- **Search never waits behind the embedder under the store lock**: `memory/search_embed.rs` embeds the queries
  first, holding only the embedder, waiting for it at most the search budget (a rebuild yields between batches to a
  waiting search), and with the budget as the request's soft deadline (`goat2_memory::semantic::with_embed_deadline`).
  A slow worker is abandoned and kept, a later search gets "busy" at once, and the abandoned request's hard deadline
  still kills a hung worker. The store search then runs with the precomputed vectors.

## Reviews (Terra gpt-6.1-terra, xhigh)
- Plan audit: BLOCK, 2 P1s, both folded into the build: a breaker that left semantic recall in `Error` forever
  (now re-armed after the cooldown), and unbounded stdin writes (now on the writer thread inside the deadline).
- Code review round 1 (1608790f4): BLOCK, P1: a stalled worker held a search for its full embed timeout, through
  the embedder lock and the request. Fixed in 2e7b7778a (bounded lock wait, search deadline, busy, hard deadline),
  P2s too (unload off the async worker; worker exits at stdin EOF mid-inference).
- Code review round 2 (2e7b7778a, the last round): BLOCK, P1: the embedder wait happened while holding the store
  mutex, so concurrent searches serialised their waits. Fixed in 33fbbb745 (queries embedded before the store lock).
  No third review round (two-round rule); the fix is proven red-first below. P2 left: a batch waits up to its
  largest request budget, so a smaller probe budget in the same batch can be exceeded (recall's 120 ms hard deadline
  still bounds it).

## Proofs (observed on a 4-core Linux x86_64 VM)
- `cargo test -p goat2-memory -p goat2-host-memory`: all pass (goat2-host-memory lib 207, goat2-memory lib 61 and
  its integration suites). 14 new tests in `memory/embed_helper/tests.rs` (the fake worker is the test binary
  itself, behind one more no-op test entry): lazy spawn, burst reuse, unload/drop reap, respawn, crash, hang, a
  worker that stops reading with a 4 MiB
  request, missing program, silent worker, wrong protocol, backoff and recovery, manager lost-worker recovery, idle
  reaper exit and re-arm, service search during a dead worker and its background rewarm, a slow worker under a
  search deadline, and six concurrent searches beside a stalled rebuild.
- Red-first: without the lost-worker recovery 2 tests fail; without the reaper re-arm 1 fails; without the search
  deadline 1 fails; with the bounded lock wait never giving up 1 fails; with round 2's `service.rs` the six
  concurrent searches took 3.009 s (bound 1.5 s).
- Load proof (AGENTS.md fake-child rule): the `embed_helper` tests 50 times in a row with `RUST_TEST_THREADS=4`
  and a busy loop on each of the 4 cores, one copy at a time: 50 passed, 0 failed (238 s).
- `cargo clippy -p goat2-memory -p goat2-host-memory -p goat2-host --tests --no-deps -- -D warnings` clean;
  `cargo fmt --all --check` clean; `pnpm check:ratchets` pass (Rust files over 1000 lines 244 / 250);
  `scripts/check-layers.py` ok; `scripts/check-discipline.ts` 0 findings.
- RSS with the real model (`crates/goat2-host-memory/examples/bekko_rss.rs`, release, 600 chunks of this repo's
  `docs/`, new `PROBE_HELPER` mode). Host process RSS / peak, and worker RSS:

  | step | in-process (before) | helper: host | helper: worker |
  |---|---|---|---|
  | start | 16.2 MB | 16.2 MB | none |
  | cycle 1 loaded | 249.7 MB (peak 439.6) | 18.2 MB | 357.9 MB |
  | cycle 1 indexed | 449.7 MB (peak 579.4) | 18.6 MB | 429.6 MB |
  | cycle 1 unloaded | 60.7 MB | 18.4 MB | none (exited) |
  | cycle 2 indexed | 513.4 MB (peak 610.0) | 18.8 MB | 374.7 MB |
  | cycle 2 unloaded | 61.1 MB | 18.5 MB (peak 18.8) | none (exited) |
  | load / index 600 chunks | 1.6 s / 14.6 s, 1.4 s / 12.8 s | 1.3 s / 13.4 s, 1.2 s / 12.8 s | |

NOT RUN: macOS and Windows runs of the helper (self-exec path, `CREATE_NO_WINDOW`, process groups); a post-merge run
on the other OSes is the follow-up. NOT RUN: whole-host RSS on a live host before and after (one server per machine;
compare live hosts after this lands). NOT RUN: `cargo test --workspace` (crate-scoped tests per the lane brief).

# Lane goat2_perf_host_memory

Rows PERF-P0-01, PERF-P0-02 and PERF-P0-03 from `docs/backlog/P0.md:77-79` (PRD Part 11). Each claim was checked
on goat2 `eae221da8` before any fix. Machine: cc-10, Linux 6.12 x86_64, 4 cores, 15 GB, glibc 2.39, rustc 1.95,
release builds. Class C3 (memory lifecycle of two host services plus one contract limit): full review.

| Row | Verdict | Evidence |
|---|---|---|
| PERF-P0-01 Bekko never unloads; arena | REPRODUCED, FIXED on `goat2_perf_host_memory` | unloaded RSS 469 -> 68 MB, loaded 562 -> 284 MB, indexing peak 786 -> 533 MB, same speed |
| PERF-P0-02 UsageLedger keeps raw events | REPRODUCED; release when idle FIXED; fold into rollups DEFERRED (coordinator 2026-12-04) | 128K events: 61-84 MB held forever -> 6-34 MB once idle |
| PERF-P0-03 allocator keeps freed memory | REPRODUCED; fixed with `malloc_trim` at the release points, no new crate; jemalloc measured, no real gain, DROPPED (coordinator 2026-12-04) | Bekko unload 355-469 MB until `malloc_trim(0)` -> 67 MB |

## How it was measured

The live host on cc-10 (`goat2-v0.1.0-nightly.20261204.1`, up 7 h 48 min) used 1,275 MB RSS, 1,195 MB of it
anonymous memory: one 153 MB block the size of the loaded Bekko model, the rest mostly glibc arena heaps of 64 and
128 MB, fully resident (`/proc/<pid>/smaps`, sizes only).

Two probes run the real host code in one process and print RSS (`/proc/self/status`) after each step. They are
committed so a reviewer can rerun them; the command is in each file's header.

- `crates/goat2-host-memory/examples/bekko_rss.rs`: `BekkoModelManager` with the real ONNX backend and the installed
  model (130 MB `model.onnx`, 34 MB `tokenizer.json`), 8 recall-sized queries and 2,000 chunks of 1,200 characters
  (the chunker's size) cut from this machine's thread logs, two load / index / unload cycles.
- `crates/goat2-host-engines/examples/usage_ledger_rss.rs`: a generated fixture of 1,200 Claude and 400 Codex sessions
  with 80 events each over 120 days (128,000 events, 40.6 MB cursor file), driven through `UsageLedgerService` with
  the host defaults (60 s refresh while subscribed, 120 s release).

`PROBE_TRIM=1` calls `malloc_trim(0)` before each reading, which shows the live set instead of RSS.

NOT RUN: whole-host RSS before and after on one machine. A second `goat2-host` next to the live one breaks the
one-server-per-machine rule; compare the Linux hosts' RSS after this lands.

## PERF-P0-01 · Bekko model and ONNX Runtime arena

Both claims hold on Linux.

- **Never unloads while a session exists.** `maybe_unload_if_idle` returned early while `active_sessions > 0`
  (`crates/goat2-host-memory/src/memory/model_manager.rs:1006,1028` @ `eae221da8`). Every engine session counts
  (`crates/goat2-host-core/src/core/actor.rs:5220`) until it stops (`actor.rs:1259,9161`), so a busy host never
  reached zero and the model stayed loaded for the life of the process.
- **The arena holds the bulk.** Live set with 600 chunks: loaded 253 MB, after indexing 607 MB. ONNX Runtime's CPU
  arena kept +354 MB until the session was dropped. With micro-batches of 8 it kept +170 MB, with 4 +85 MB, and
  with the arena off +1 MB.
- **glibc keeps the rest.** After unload, RSS stayed at 355-469 MB until `malloc_trim(0)` brought it to 67 MB. Parsing
  `tokenizer.json` alone peaks at 400 MB for a 94 MB result.

The fix has three parts.

- The model unloads `MEMORY_SEMANTIC_IDLE_UNLOAD_SECS` after its last embedding use, sessions or not, and the limit
  goes from 600 to 180 s (`crates/goat2-contracts/src/limits.rs`). A session ending no longer restarts the clock.
  A search on an unloaded model already rewarms it in the background (`memory/service.rs` `search_hybrid`,
  `search_hybrid_batch`). The first recall after an idle unload therefore uses the Exact and FTS lanes: its deadline
  is 120 ms and a load takes about 1 s.
- ONNX Runtime runs without its CPU arena, in micro-batches of 4 instead of 16 (`crates/goat2-memory/src/onnx_backend.rs`).
  Each run pads to its longest window and attention grows with batch x seq², so 16 x 512 tokens peaked at 818 MB;
  4 peaks at 461 MB and indexes as fast (600 chunks: 25.5 s against 23-24 s with the arena).
- `goat2_host_kit::heap::release_free_heap()` (`malloc_trim(0)` on Linux glibc, nothing elsewhere) runs after a
  load, after an unload and when a vector rebuild finishes.

RSS on the host path, 2,000 chunks, no extra trims (the before run's cycle 2 overlapped a build, hence 113 s):

| Step | before | after |
|---|---|---|
| start | 23.6 MB | 23.5 MB |
| cycle 1 loaded | 447.9 MB | 256.9 MB |
| cycle 1 indexed | 672.9 MB | 472.4 MB, 257.0 MB after the rebuild's closing trim |
| cycle 1 unloaded | 355.2 MB | 68.0 MB |
| cycle 2 loaded | 562.3 MB | 283.5 MB |
| cycle 2 indexed | 786.4 MB | 533.3 MB, 282.5 MB after the rebuild's closing trim |
| cycle 2 unloaded | 468.5 MB | 68.5 MB |
| indexing 2,000 chunks | 61.0 s, 112.7 s | 62.0 s, 58.5 s |

Test: `idle_unload_follows_the_last_embedding_use_even_while_sessions_run` (`model_manager.rs`). It failed on the
old rule (`model_manager.rs:2364`: still loaded with a session running) and passes now. It replaces
`ten_minute_idle_auto_unload_respects_active_sessions`, which asserted the old rule.

Review round 1 (gpt-6.1-terra, APPROVE at 42de58ac2, no P0/P1) found two P2s, both fixed red-first. The reaper now
checks the idle time again after it takes the embedder lock, and an embedding marks its end as a use as well, so a batch
longer than the idle timeout is not idle the moment it ends. Test:
`embedding_longer_than_the_idle_timeout_is_not_idle_when_it_ends` (failed at model_manager.rs:2458 without the fix).

GOAT 1 has no local embedder at `916b5ccc1b2` (no ONNX or Bekko code), so there was nothing to lift.

## PERF-P0-02 · Usage ledger events

The claim holds. Once anything opens the ledger, `UsageLedgerService` keeps one `UsageLedger` with every parsed event
(`CursorStore.files[*].events`, `usage_ledger/cursor.rs:85`) for the life of the host. Three things open it: a
subscriber, a peer's `/mesh/usage` (`crates/goat2-host-ws/src/ws/peer.rs:342-371`), and the pricing refresh, which
opens the full ledger to install prices (`usage_ledger/service.rs` `refresh_pricing_with`, started by
`crates/goat2-host/src/server.rs:614`). The app subscribes only while the Usage screen is open
(`apps/web/src/usage/UsageMode.tsx:27`). Live set: 47 MB for 128,000 events (about 370 bytes each); building one
snapshot adds 48 MB that glibc keeps.

The fix: when nothing subscribes and the ledger has gone unused for `DEFAULT_RELEASE_AFTER` (120 s), the service drops
the parsed events and trims the heap; the next scan reopens them from the cursor file. The cached snapshot stays, so
`query(false)` and the peer's cached answer are unchanged. A ledger without a cursor file is never released. If a
cursor save failed, the release saves first and keeps the ledger when that save fails too. Any use (scan, pricing
change) wakes the idle loop, so a ledger a peer opened is released as well.

RSS with host defaults:

| Step | before | after |
|---|---|---|
| Usage screen open, incremental scan | 61.0 MB | 95.9-109.3 MB (same live data; glibc varies between runs) |
| Usage screen closed 200 s ago | 61.1 MB | 6.3 MB, 34.1 MB in a second run |
| peer `/mesh/usage?refresh=true`, no subscriber | 83.9 MB | 93.0 MB |
| 200 s after that peer query | 83.6 MB | 6.1 MB, 29.6 MB in a second run |

Tests in `usage_ledger/service_tests.rs`: the idle release test failed on the old behaviour (`service_tests.rs:292`)
and passes now. Its peer-path step fails without the wake (checked by removing it). The two guard tests, no cursor
file and unsaved cursor, each fail when their guard is removed.

Deferred, an owner option (coordinator 2026-12-04: the idle release is enough for now): folding old events into
day and session rollups. With the release, the events exist only while the Usage screen is open, or for 2-3 minutes
after a peer query or a pricing change. Folding would change how history is priced (context-tier prices are per event;
pricing overrides re-price history) and how resumed Claude transcripts are deduplicated across files (that needs
every message id). Take it up only if the open-screen footprint (47 MB live for 128,000 events) matters.

Review round 1, P2, fixed red-first: a ledger is released only when its cursor file, pricing cache and overrides file
are all configured, so fetched prices or overrides held only in memory are never dropped. The guard test
`ledger_without_its_files_on_disk_is_never_released` covers all three cases (failed at service_tests.rs:339 without the fix).

GOAT 1 has no usage ledger at `916b5ccc1b2`.

## PERF-P0-03 · Allocator

The claim holds on Linux: glibc keeps freed heap (Bekko: 355-469 MB after unload until `malloc_trim(0)`, 67 MB after).
This branch trims where the two large structures are dropped (above). Measured alternatives on the fixed code:

| Reading | glibc + trims (this branch) | `MALLOC_ARENA_MAX=2` | jemalloc (tikv-jemallocator 0.6) |
|---|---|---|---|
| ledger, Usage screen open | 95.9 MB | 97.4 MB | 97.8 MB |
| ledger, closed 200 s ago | 6.3-34.1 MB | 7.3 MB | 8.0 MB |
| ledger, peer query | 93.0-116.9 MB | 103.5 MB | 70.5 MB |
| ledger, 200 s after peer query | 6.1-29.6 MB | 7.5 MB | 8.4 MB |
| ledger reopened from cursor file | 51.9 MB | 93.8 MB | 53.6 MB |
| Bekko loaded | 256.9-283.5 MB | | 434.9 MB |
| Bekko after rebuild trim | 257.0-282.5 MB | | 243.5 MB |
| Bekko unloaded | 66.3-68.5 MB | | 68.6 MB |

Verdict (coordinator 2026-12-04: jemalloc dropped, `malloc_trim` kept): no new crate. jemalloc saves nothing once the trims are in. It holds 150 MB more with Bekko loaded, it would
not cover ONNX Runtime (C++ allocates through glibc either way), and it would add a C build to every target.
`MALLOC_ARENA_MAX=2` is mixed. The jemalloc build was a measurement-only change and is not on the branch.

Open for the owner: retention outside these two services (the live host's arena heaps) needs a whole-host
measurement first. A periodic trim is the cheap next step if the post-landing numbers still show it.

## Note for the engines lane · Codex child arena cap (not in this slice)

| Row (proposed) | Problem | Where to look first | Target |
|---|---|---|---|
| Codex child jemalloc arenas | GOAT 1 starts every Codex app-server with `_RJEM_MALLOC_CONF=narenas:2` unless the user's environment already sets it (`apps/server/src/provider/codexNativeLaunch.ts:36-37,258` @ `916b5ccc1b2`; its comment: only Codex's Linux musl builds link jemalloc, two arenas keep each idle app-server small). GOAT 2 sets nothing (`rg _RJEM_MALLOC_CONF crates`: no match), so each Linux Codex child keeps jemalloc's default arena count. | `crates/goat2-engine-codex` launch environment | lift v1's default (keep a user-set value), then measure one idle Codex child's RSS before and after on Linux |

## Machine note (cc-10)

While this lane ran, `goat2-memory` and everything that links ONNX Runtime failed to link on cc-10 with "unable to find
library -lstdc++": `cc` is clang 18, which picks the GCC 14 tree, and `libstdc++-14-dev` was missing. The lane used
`LIBRARY_PATH=/usr/lib/gcc/x86_64-linux-gnu/13` per command. The owner has since installed `libstdc++-14-dev` on
every cc VM (cc-01..15, 2026-12-04), so the workaround is no longer needed.

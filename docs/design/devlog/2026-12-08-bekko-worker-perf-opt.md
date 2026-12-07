# R4-BEKKO-OPT: Bekko embedding worker memory, speed and Korean mixed-script recall

## Goal
After R4-BEKKO-HELPER moved the Bekko ONNX session into `goat2-host --memory-embed-worker`
(`docs/design/devlog/2026-12-08-perf-p1-02-bekko-default-on-helper.md`), make the worker itself smaller and
faster, check whether vector storage can be leaner, and fix any clear Korean/CJK recall gap in the
Exact + FTS5 lanes. Scope: `crates/goat2-memory`, `crates/goat2-host-memory`. Class C2 (one worker's runtime
settings, one tokenizer rule, no wire or schema change, no new dependency).

## Baseline (origin/goat2 71ff7ddfb2, Apple M5 Pro, macOS 27.0, release)
Probe: `crates/goat2-memory/examples/bekko_bench.rs` (new). It loads the installed model
(`bekko-embedding-v1-a8m` rev c721113d, 130 MB fp32 `model.onnx`, 34 MB `tokenizer.json`) with the same
`OrtBekkoInferenceBackend` the worker runs, embeds 16 search-sized queries one at a time, then 600 chunks of
1,200 characters in batches of 16 (the vector rebuild's batch), and records every vector. Corpus: this
repository's `docs/design/` plus 51 Korean-heavy `docs/` and `crates/` files. On macOS `ps` RSS also counts
pages malloc freed but the kernel has not taken back, so the table uses the physical footprint
(`vmmap --summary`, what Activity Monitor shows).

- Load 0.33 s; query p50 1.4 ms; 600 chunks 11.8-13.7 s (44-51 chunks/s).
- Footprint 469 MB after load, 682-707 MB after indexing, and the peak never comes back down
  (current = peak). `ps` RSS: 725 MB loaded, 955 MB indexing.
- `vmmap` after indexing: 281 MB of live malloc allocations; `Malloc Large (empty)` 364 MB and
  `Malloc Small (empty)` 224 MB are freed blocks malloc keeps dirty. Nothing leaks: the extra memory is freed
  memory macOS malloc does not return. `malloc_zone_pressure_relief` (NULL or the default zone) returns 0 bytes
  on macOS 27, so it cannot be used to give it back.
- Two runs of the same binary give identical vectors (cosine min 0.999999, top-10 116/116).

## What was measured (same corpus and machine; footprint after load / after indexing)

| Setting | Load | Indexed | Index time | Vectors vs baseline |
|---|---|---|---|---|
| baseline: arena off, runs of 4 windows in input order | 469 MB | 682-707 MB | 13.7 s | identical |
| length-sorted runs under a 2,048-token budget | 469 MB | 707 MB | 8.4 s | identical |
| + `session.disable_prepacking` | 467 MB | 706 MB | 8.5 s | identical |
| + memory pattern off / intra-op spinning off | same | same | same | identical |
| intra-op threads 2 / 5 / 8 (default 4) | same | same | 12.4 / 9.7 / 7.2 s | identical |
| + CPU arena on | 468 MB | 515 MB | 8.7 s | identical |
| + `MallocLargeCache=0`, arena off | 189 MB | 225 MB | 2.4x slower | identical |
| **+ CPU arena on + `MallocLargeCache=0` (chosen)** | **201 MB** (peak 364) | **326 MB** (peak 364) | **8.7 s** | **identical** |

Identical = cosine min 0.999999 over 616 vectors and the same top-10 chunks, in the same order, for all 116
probes (16 queries + 100 chunks) (`bekko_bench --compare`).

## Decisions
1. **Length-sorted, token-budgeted runs** (`onnx_backend/windows.rs` `batches`): every window of one
   `embed_batch` call is sorted by length and packed while rows x longest <= 2,048 padded tokens (the old
   4 x 512 worst case, so the per-run peak cannot grow), at most 32 rows. Short chunks no longer pad to a
   512-token neighbour. 600 chunks: 13.7 s -> 8.4 s, same vectors. All platforms.
2. **CPU arena on macOS only** (`CPU_MEMORY_ARENA`). Linux keeps it off: there glibc returns freed tensors and
   the arena held its high-water mark (+354 MB, PERF-P0-01). On macOS the arena lets runs reuse blocks instead
   of leaving each run's freed tensors dirty: 707 -> 515 MB after indexing.
3. **`MallocLargeCache=0` in the worker's environment on macOS** (`embed_helper.rs` `Worker::spawn`). This turns
   off malloc's cache of freed large blocks for the worker process only, so the ~270 MB ONNX Runtime frees after
   building the session goes back to the OS. Without the arena it costs 2.4x in speed (each run maps fresh pages);
   with it there is no cost. An OS that ignores the variable keeps today's behaviour.
4. **Threads stay at min(cores, 4).** 8 threads index 15% faster on this machine, but the worker runs next to the
   user's work and the cap is what keeps it polite; 5 was slower than 4 (efficiency cores).
5. **No Core ML.** It needs `ort`'s `coreml` feature, which swaps the macOS ONNX Runtime download for another
   build (`aarch64-apple-darwin+coreml`), and a separate Core ML compile per input shape; this model's inputs vary
   in length on every run. With a CPU query at 1.4 ms and the memory now dominated by weights, it is not worth a
   different runtime binary on one platform. Not built or measured.
6. **Vector storage unchanged.** `.index/bekko-vectors.bin` is already int8 with a per-vector scale
   (`semantic.rs` `quantize_i8`, `dot_f32_i8`): 384 bytes per chunk, 3.8 MB for 10,000 chunks, read once and
   scanned in memory. f16 would double it; mmap or streaming would save at most those few MB. No change, so
   no schema or accuracy risk.
7. **Korean particles after Latin/digit words** (`search.rs` `strip_hangul_suffix`,
   `token_matches_substantive`). `API를`, `PR이`, `goat2에서` are one token, and the particle rule only ran on
   all-Hangul tokens, so `API를` found nothing (exact lane: `api를` != `api`; trigram: no `api를` in the text)
   and the exact lane missed `macmini` in a note that says `macmini에서`. Now a non-Hangul word followed by a
   Hangul tail that is exactly one particle drops the particle; any allomorph is accepted because the 받침 of a
   Latin letter is unknown. `goat2앱` and `api문서를` stay whole. The document side uses the same rule.

## Proofs
- Red first: `cargo test -p goat2-memory --test search_hangul` before the search.rs change: 2 failed
  (`latin_and_digit_words_shed_a_trailing_korean_particle`: `api를` != `api`;
  `v2_exact_lane_matches_latin_words_written_with_korean_particles`: query `API를` returned no hits). After: 6 passed.
- New unit tests: `windows::tests::batches_sort_windows_and_respect_the_token_budget`,
  `batches_cap_rows_of_short_windows`, `onnx_backend::tests::ort_backend_batch_vectors_match_one_input_at_a_time`
  (a 1,200-token three-window input mixed with short ones; each vector equals its input embedded alone).
- Real-model agreement: the table above (`bekko_bench --compare` against the baseline binary's vectors).

## Real worker, long run (after; `crates/goat2-host-memory/examples/bekko_rss.rs` with `PROBE_HELPER`)
`goat2-host --memory-embed-worker` (release) started by `HelperBekkoInferenceBackend`, as the host does, on a
scratch data dir holding a copy of the model. 2,000 chunks of mixed length, two load / index / unload cycles.
Worker footprint (vmmap): 184 MB loaded, 195 MB after 8 queries, 316 MB after 2,000 chunks; cycle 2 the same
(184 / 195 / 316 MB). The worker's peak, 479 MB, is reached while ONNX Runtime builds the session and is not
raised by indexing; the arena's high-water mark did not grow over 4,000 chunks of varying shape. Index
27.6 s / 29.5 s (72 / 68 chunks/s); the host process stays at 27-29 MB.

Same 2,000 chunks in-process, before (baseline binary) and after (`MallocLargeCache=0`, as the worker):

| | before | after |
|---|---|---|
| `ps` RSS loaded / indexing peak | 736 / 1,007 MB | 523 / 650 MB |
| footprint loaded / indexed | (469 / 682-707 MB at 600 chunks) | 212 / 339 MB, peak 374 MB |
| index 2,000 chunks | 40.7 s (49 chunks/s) | 28.9 s (69 chunks/s) |
| query p50 | 1.1 ms | 1.1 ms |
| vectors | | 2,016 vectors cosine min 0.999999; top-10 116/116 same order |

The batching bound is on the model's own tensors: rows x longest window <= 2,048 tokens, which also bounds
rows x seq^2 by the old 4 x 512 run. It does not prove ONNX Runtime's allocator peak in general; the evidence for
that is the measured peak above, and the worker still exits when idle (120 s), which returns everything.

## Reviews (Terra gpt-6.1-terra, xhigh)
- Plan audit (fab01c7747): PASS, no P0/P1. P2s, all fixed before code review:
  1. `PR이` -> `pr` dropped the term (non-Hangul terms need 3 characters). Now the word must keep 3 characters,
     like the Hangul rule's two-syllable stem, so `PR이` stays as it was (`search.rs` `strip_particle_after_word`).
  2. The deterministic hash embedder (`semantic.rs`) stems with the same function, so its vectors would have
     moved under the same model id. It now stems only all-Hangul tokens, exactly as before.
  3. Peak under long, changing shapes: measured above (two cycles of 2,000 chunks, no growth).
- Code review round 1 (d1076ad680): PASS, no P0/P1. One P3 fixed: `bekko_bench --compare` now rejects files whose
  vector dimensions differ instead of comparing truncated vectors. No second round (no P0/P1).

## Gates (on the final tree, this Mac)
`cargo fmt --all --check`; `cargo test -p goat2-memory -p goat2-host-memory` (goat2-host-memory lib 207, goat2-memory
lib 64, integration suites 44, 0 failed); `cargo clippy -p goat2-memory -p goat2-host-memory -p goat2-host --tests
--no-deps -- -D warnings` and the same for `--examples`; `cargo check --workspace --tests`; `pnpm check:ratchets`;
`node scripts/check-discipline.ts`; `python3 scripts/check-layers.py --manifests`: all exit 0.

NOT RUN: Linux and Windows worker measurements (batching applies there; the arena and `MallocLargeCache` changes are
macOS-only, so Linux/Windows memory behaviour is unchanged by design but their speed gain is unmeasured). NOT RUN:
Core ML execution provider (not built, see decision 5). NOT RUN: `cargo test --workspace` (crate-scoped per the
lane brief). NOT RUN: whole-host RSS on a live host. NOT RUN: Korean recall on a corpus beyond the tests.

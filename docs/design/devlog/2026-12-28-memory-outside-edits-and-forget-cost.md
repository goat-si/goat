# Memory: outside edits, received forgets and what the earlier performance fixes still do

## Goal
An edit made in another editor reaches semantic search and the other machines without the host reading the whole memory
folder again and again, and a sync with a long history of forgets costs one pass over the turn receipts. The entries of
2026-12-26 and 2026-12-27 on the embedding worker, the text index and episodic recall are checked against the live paths.

## Baseline & Audit Evidence
Baseline `origin/goat2` 3c6c14ae (2026-12-28). Observed there: `cargo test -p goat2-host-memory` 461 passed, 1 ignored.

Did not hold:
- `crates/goat2-host-memory/src/memory/service/background.rs:216`: the refresh after an outside edit (2026-12-27) never ran
  in the app. The watcher calls back on its own thread, where `Handle::try_current()` fails, and the code skipped the
  refresh without a word. The edited page got its own row in the text index, but its vectors were not built and no peer was
  told. The tests called the handler from inside the runtime and passed.

Found:
- The same place started one refresh per edit. While a long vector build runs, each of them waits on a thread of the
  blocking pool that the whole host shares: 41 refreshes for 41 edits.
- `service/sync.rs:131` and `:343`: a snapshot, or a batch of forgets, read every receipt file once for each forget. A
  snapshot carries every forget the peer ever recorded, and retention adds one for each daily note it retires.
- `service/sync.rs:414`: the purge progress file was written, with fsync, for each forget, on a thread of the async runtime.

Held:
- Embedding worker, with the real model (table below): its memory does not grow while it indexes, and it is gone after an
  unload. The host process stays flat. The 10 minute age limit did not come up in that run.
- From reading and the existing tests: idle unload, memory pressure, the order of model states, character boundaries, the
  row by row refresh and its retries, short words, dream auto-apply and episodic recall, and the limits on receipts,
  session files, history, the sync journal and the inbox.

## Decisions
1. **The watcher callback enters the runtime** that started the watcher. The refresh therefore runs in the app for the first
   time, and it costs processor time that the broken version did not use.
2. **One task refreshes for all outside edits.** Edits that arrive meanwhile share the next pass. After every pass the task
   rests nine times as long as the pass took, at most 30 s, also when no newer edit has come yet. The first edit after a
   rest starts at once. Peers hear of an edit after its pass, as the earlier code intended.
3. **With memory off, an outside edit refreshes only the text index** and never loads the model. Turning memory on embeds
   what was skipped.
4. **Received forgets are scrubbed in one pass** (`ForgottenItems`). It removes at least what the loop removed. When a text
   matches by path and by sentence in one batch, the stored question goes too, which depended on the order before.
5. **The purge progress is written once per batch.** It still follows the newest 64 forgets. Every device named in a batch of
   operations is waited for. A snapshot passes only its newest 64, so devices that left long ago do not come back.
   When all 64 places are taken by unfinished forgets, a new one that is already finished is now the one left out.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/721eac44` | memory bloat sweep, wave 4 | this entry | eb2a5c0d plus this entry (2026-12-28) |

## Verification Proofs
Each new behaviour had a failing test first. On the old code: 480 receipt reads where 12 are needed, 70 writes for 70 retired
notes, 41 refreshes for 41 edits, and no refresh within 20 s through the real watcher.

`cargo run -p goat2-host-memory --example memory_bloat_bench` (Linux, 4 shared cores, memory crates and third-party crates at
opt-level 2, not a release build). Processor time; the elapsed times varied with other load on the machine:

| Case | Before | After |
|---|---|---|
| Snapshot, 100 old forgets, 100 receipt files (7 MB), first | 7,310 ms, 707.6 MB read | 150 ms, 8.0 MB read |
| The same snapshot again | 3,040 ms, 707.6 MB read | 30 ms, 7.1 MB read |
| Snapshot, 500 old forgets, 200 receipt files (14 MB), first | 51,480 ms, 7,074 MB read | 710 ms, 18.9 MB read |
| The same snapshot again | 48,150 ms, 7,071 MB read | 90 ms, 14.3 MB read |
| Retention retires 200 daily notes | 950 ms, 32.4 MB written | 630 ms, 29.9 MB written |
| 30 s of an editor saving every second, 1,000 pages | 1,560 ms, 0 refreshes (broken) | 4,700 ms, 5 refreshes |

The last row is a cost, not a saving: it is what the refresh takes now that it runs.

`bekko_rss` with the pinned model in a worker process, 600 chunks, two cycles: worker 240.8 MB after loading, 242.1 MB after
600 chunks, no process after the unload, 242.0 MB in the second cycle. The host process stayed at 16 MB.

On eb2a5c0d:
- `cargo test -p goat2-host-memory`: 471 passed, 0 failed, 1 ignored.
- `cargo clippy -p goat2-host-memory --all-targets -- -D warnings`, `cargo fmt --all -- --check`: clean.
- `pnpm check:ratchets`: 0 FAIL. `check-layers.py --manifests` and `check-discipline.ts`: clean.
- The 12 tests for outside edits and received forgets, 25 runs in a row: all passed.
- `cargo test -p goat2-host-mesh --lib -- memory`: 33 passed.
- One earlier full run failed in `searches_beside_a_stalled_rebuild_answer_from_fts_within_their_own_budgets`: 1.52 s against
  a limit of 1.5 s on a loaded machine. It does not use the changed code, passed 25 of 25 alone and in the later full runs.

Two independent reviews (claude-opus-5-6, high): 0 P0 and 0 P1 in both. The first had 2 P2 and 5 P3, the second 1 P2 and 3 P3.
Fixed: the model starting while memory is off, the rest that a slower editor could skip, a device missing from the trusted
ones, a refresh during a shutdown, and skipped vectors after memory is turned on. eb2a5c0d fixes the second review and was not
reviewed again.

NOT RUN: a release build, macOS and Windows, `goat2-host-core` and the rest of the workspace, the packaged app, two real
machines.

## Open Gaps
1. The refresh indexes a page as it is on disk. A secret or a forgotten sentence that a person pastes into a page is refused by
   the step for the single page, and the refresh then writes it into the text index and the vectors. A rebuild always did that,
   and exact search reads the same file. Next step: the same checks in `load_searchable_docs` of `crates/goat2-memory`.
2. A status refresh reads and hashes every page to count them (50 to 120 ms of processor time for 1,000 pages, at most twice a
   second). Next step: count the files in `status_snapshot` of `crates/goat2-memory`.
3. The dream cursor keeps up to 50,000 ids and is written in full after each session (1.6 MB at the limit).
4. A watcher pass holds the text of every page at once (8 MB for an 8 MB folder).
5. No test forces an edit into the short moment in which the refresh task ends. Both reviews traced it by reading.

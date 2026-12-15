# Cold storage wiring: host seam, background pass, doctor and Settings > Storage

## Goal

Idle threads move into cold storage (sealed history, packed tool output) without anyone asking, and a
person can run the same pass from Settings > Storage > Compact storage or `goat2 doctor --storage`. A
real data folder (about 270,000 files before compaction) measures Complete instead of Partial.

## Baseline & Audit Evidence

- Baseline: `375678fd46` (thread-store cold storage: `ColdPolicy`, `ColdReport`,
  `Store::cold_candidates`, `Store::compact_cold_thread`) on `origin/goat2` `de5ec10b87`.
- Inferred from reading: the host's store is `SearchingStore` around `LaneAStore`
  (crates/goat2-host-search/src/search/wrapper.rs), the only production `ThreadStore` wrapper; the other
  `impl ThreadStore for` hits are test doubles. `doctor --reindex-threads` opens the store offline and
  refuses while a host holds it (crates/goat2-host-cli/src/cli/domains/history_cmd.rs).
- `host-core-src-lines` had 6 lines of headroom and `goat2-host-src-lines` only shrinks, so the loop
  itself lives in crates/goat2-host-store/src/store/cold_loop.rs (`spawn_cold_maintenance`) and
  host-core adds one 6-line gate in `Host::start_real_server_services` (host_services.rs).
- Observed: started from the startup recovery path instead, the loop ran in every test host, also those
  on a paused tokio clock, where its 15-minute ticks fire back to back. The goat2-host lib suite then
  failed `server::tests::status_is_running_only_when_the_host_json_server_answers_as_itself` in 4 of 5
  runs (base `375678fd46`: 5 of 5 passed; the same tree without the spawn: 2 of 2 passed). Real-engine
  hosts only (production and `goat2 service`) start it now.

## Decisions

- One pass for every caller: `run_cold_pass` in crates/goat2-host-store/src/store/cold_pass.rs. The
  background loop and the `compact_storage` handler (Settings, `goat2 doctor --storage`) run it, so counts and skips
  match. A thread that fails or is skipped is held back for a day by a `ColdBackoff`.
- Background: every 15 min, at most 25 threads or 2 s per tick, `ColdPolicy::default()` (7 days, archived
  1 day). A tick waits while any CPU, memory, load, event loop or thermal pressure reason is raised; disk
  pressure does not hold it. A read-only store makes the pass return early. The gate takes the store per
  tick through a weak host handle (a dropped host still closes its store), ends the loop once the host is
  gone or shutting down, and an aborted task stops the blocking pass at the next thread (`StopOnDrop`).
- Wire (C4): `ClientFrame::CompactStorage { reqId, clientRequestId, dryRun?, minIdleDays? (0..=3650) }`,
  closed decoder; `CommandValue.storageCompaction: StorageCompaction`; `host_status.storageCompact`
  (local UI windows only; phone policy LocalUiOnly beside `measure_storage`). The handler works 10 s per
  pass, single flight, and answers within 50 s; `remaining` counts idle threads it did not reach.
- `goat2 doctor --storage [--dry-run] [--days <n>]`: through the running host's `compact_storage`,
  repeated while it makes progress. With no host it refuses (review R1 P1: an offline `Store::open`
  runs startup recovery, settling interrupted runs without the host that reports them to parents; the
  first version had an offline route).
- Settings > Storage: a Compact storage row after the GOAT folders row, shown only when
  `storageCompact` is advertised; after a pass the folders are measured again.
- Scanner ceilings: 100,000 -> 1,000,000 entries in ws/storage_measure.rs (its 5 s deadline stays) and in
  goat2-host-diagnostics storage.rs, which had no time bound and now stops after 20 s as well.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/7391fda0` | implementation sub-agent | this wiring, on `375678fd46` | see the commit that adds this entry (2026-12-16) |

## Verification Proofs

Observed on this branch (working tree of the commit adding this entry), 2026-12-16:

- `cargo test -p goat2-host-store -p goat2-host-search -p goat2-host-cli -p goat2-host-ws -p goat2-host-diagnostics -p goat2-host-ports`
  -> exit 0 (store 120, search 109, cli 122, ws 489, diagnostics 85, ports 364 unit tests, 0 failed).
- `cargo test -p goat2-contracts` -> exit 0, 0 failed (new tests/storage_compaction.rs; generated files
  blessed with `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`).
- `cargo test -p goat2-host --test storage_compaction_ws --test storage_measurement_ws --test admission` -> ok.
- `cargo clippy --locked` on contracts, host-store, host-search, host-cli, host-ws, host-diagnostics,
  host-ports, host-core and goat2-host `--all-targets -- -D warnings` -> exit 0; `cargo check --locked
  --workspace --all-targets` -> exit 0; `cargo fmt --all -- --check` -> exit 0.
- `pnpm -r typecheck` -> exit 0; `pnpm check:ratchets` -> exit 0 (host-core-src-lines 91495 / 91495);
  `node scripts/check-web-i18n.ts` -> 0 missing keys; `python3 scripts/check-layers.py --manifests` -> ok.
- `vitest run` storageCompaction.test.tsx, storageMeasurement.test.tsx, host/storageMeasurement.test.ts
  -> 17 passed; `pnpm --filter @goat2/client test` -> 2489 passed.
- `cargo test -p goat2-host --lib` with the loop in `start_real_server_services` -> 110 passed, 3 of 3
  runs (before the move: 1 of 5).
- `cargo test -p goat2-host-core --lib`: 623 passed in 3 of 5 runs; the other 2 failed only
  `core::actor::checkpoint_stop_tests::a_run_stopped_after_editing_files_keeps_its_turn_diff` (the run
  completed before the stop). Base `375678fd46` fails it too (1 of 4 full runs), so it is not this change.
- `cargo test -p goat2-host --test phone_ws`: `paired_phone_end_to_end_hello_cards_start_thread_subscribe_and_presence`
  fails on base `375678fd46` as well (`board_ws/1` missing from its expected list).
- NOT RUN: `cargo test -p goat2-host-core` integration tests and the rest of `cargo test -p goat2-host`;
  Windows and Linux runs; the Electron app.

## Open Gaps

- `phone_ws::paired_phone_end_to_end_hello_cards_start_thread_subscribe_and_presence` fails because the
  hello capability list now carries `board_ws/1` (#6097) and the test's expected list does not; this
  diff touches neither.
- Search index (FTS) maintenance belongs to another worker; the coordinator wires its call.

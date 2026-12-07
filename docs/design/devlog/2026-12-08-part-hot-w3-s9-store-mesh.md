# PART_HOT W3 slice 9: the store.rs, fleet_updater.rs and pen_links.rs splits

## Goal

Three files over 5,000 lines in three independent crates are cut into topic modules with zero behavior change:
`crates/goat2-thread-store/src/store.rs` (6,476 lines), `crates/goat2-host-service/src/service/fleet_updater.rs`
(6,507) and `crates/goat2-host-mesh/src/pen_links.rs` (5,557). All three parents end under 5,000 lines, every new
production module under 950, `rust-file-lines-over-5000` goes down by exactly 3, `rust-file-lines-over-1000` does
not go up, and tracing targets, public paths and the `cargo test --lib -- --list` names of the three crates stay the same.

## Baseline & Audit Evidence

- Baseline goat2 `71ff7ddfb` (2026-12-07); rebased onto goat2 `aeaafb29b` (#4394 W3 slice 6, #4398 W3 slice 7, #4399 W3 slice 10 and others landed; neither touches these three crates, only the ratchet ceiling conflicted) before the PR opened. Observed: no open PR against goat2 touches any of the three files
  (`gh pr list --state open --base goat2 --json files`), so the split conflicts with no pending work.
- Observed facts that shape the edits (from a scratch Rust lexer over the three files):
  - `store.rs` is 1,170 lines of types and helpers, an inline `rc2_machine_tests` module, one 4,419-line
    `impl Store`, `pub mod testing` and `mod tests`. No `tracing` calls, no `super::` paths outside `use super::*`.
    `rc2_machine_tests` reads fixtures with `include_str!("../../goat2-contracts/...")`, a path relative to the file
    holding it, so it stays inline in the parent (moving it would mean editing five string literals).
  - `fleet_updater.rs`: a 1,302-line `impl FleetUpdater`, free helpers, `LiveFleetBackend` with a 568-line inherent
    impl and a 691-line `FleetBackend` impl, `pub mod test_support` (`cfg(any(test, feature = "test-support"))`),
    a 1,994-line `mod tests` and the `#[path]` `install_tests` module. Its four `tracing::warn!` calls are in
    `impl FleetUpdater`, which stays. Moved code has 10 `super::` paths and 2 doc links with `super::`, which
    become `crate::service::` (`fleet_updater` is `crate::service::fleet_updater`). Three items are already
    `pub(super)` (`TargetProbeOutcome`, `probe_single_target`, `server_entry_id`); they stay in the parent so their
    visibility is unchanged.
  - `pen_links.rs`: types, bindings and transports, a 3,453-line `impl PenLinks`, background task functions and
    the `#[path]` test module. 15 `tracing::warn!` calls sit in moved code (bindings, `decide`, reconcile, link events).
  - No `macro_rules!`, `module_path!`, `file!`, `line!`, `env!` or `#[path]` in moved code; the only `include_str!` is
    the one above.
- Terra (gpt-6.1-terra xhigh) P/A audit and review: APPROVE, no P0/P1 (Review below).

## Decisions

Method (the slice 2 and 5 pattern, `2026-12-08-part-hot-w3-s5-mcp-dispatch.md`):

- Cuts fall on whole top-level items, or whole methods of an inherent impl, with their leading docs, attributes and
  comments. Moved items keep their order inside each new file. A split inherent impl becomes one `impl X { ... }`
  block per child file with the same header; the parent keeps the first group of methods in the original block.
- New files live in `store/`, `fleet_updater/` and `pen_links/` next to each parent, declared with `mod x;` after the
  parent's imports. Each starts with `//!` topic docs and `use super::*;`. The parent re-exports a child with
  `pub use x::*;` when it holds `pub` items and `use x::*;` when it holds only private ones, so
  `goat2_thread_store::store::*`, `goat2_host_service::service::fleet_updater::*` and `goat2_host_mesh::pen_links::*`
  paths keep resolving. Children holding only impl blocks get no re-export.
- Moved private items and private methods or associated consts of moved inherent impls become `pub(super)`.
  `pub`/`pub(crate)` items are unchanged; trait impls are untouched.
- Structs whose private fields another topic file or the tests use stay in the parent while their impls move
  (the compiler named them): `ScriptOutput` (fleet_updater), `PenCardSource` and `ProbeReservations` (pen_links).
  `Store`, `Shared`, `Slot`, `FleetUpdater`, `LiveFleetBackend`, `PenLinks`, `Member` and the mux/interest state
  types stay in their parents as well.
- Moved `tracing::` calls get `target: "goat2_host_mesh::pen_links"`, the target they had, so `GOAT2_LOG` filtering is
  unchanged. Their `module_path`, file and line metadata follow the new files.
- Inline `mod tests` of `store.rs` and `fleet_updater.rs` and `pub mod test_support` of `fleet_updater.rs` move whole
  to `tests.rs` / `test_support.rs` (body dedented one level, except lines inside multi-line string literals), with
  the attributes kept on the `mod x;` declaration, so module paths and test names are unchanged.
- Ratchets: `rust-file-lines-over-5000` 9 -> 6 (9 is the ceiling after #4394, #4398 and #4399; the first push said 16 -> 13 on `71ff7ddfb`). `rust-file-lines-over-1000` stays 243 (ceiling 250): the three
  parents were and stay over 1,000 lines, and no new production file reaches it.

store.rs line map (baseline lines of each item's first token; leading docs and comments go with the item):

| Lines | Destination | Content |
|---|---|---|
| 1-647 | parent | imports, consts, options, startup report types, `Slot`, `Shared`, `Store`, `StoreLock` |
| 648-958 | `store/file_identity.rs` | `NEXT_LOG_KEY`, `FileId`, file and inode identity, Windows ids, volume problems |
| 960-1523 | parent | refusal texts and helpers, `rc2_machine_tests` (include_str!), `read_card_file` |
| 1524-2272 | parent | `impl Store` head: `lock_held`, `open`, path, identity and refusal helpers, `settle`, tail checks |
| 2276-2658 | `store/rows.rs` | `index_complete`, slots, `load_row`, restore intents, trash, committed and abandoned creates |
| 2662-3365 | `store/recovery.rs` | hot lines, `recover_segments`, `replay_folder`, `rebuild_from_folders`, `recover_startup`, refold, tail, `ensure_ready` |
| 3370-3781 | `store/create.rs` | `persist*`, `sync_log`, cache writes, `create_thread*`, `restore_thread_dir` |
| 3787-4176 | `store/recovery_append.rs` | `append`, recovery scan/boundary/append, `recovery_range`, `recovery_history`, recovery head checks |
| 4182-4779 | `store/compact.rs` | `compaction_plan`, `compact`, `segments_for_read`, `validate` |
| 4781-5038 | `store/write.rs` | `append_locked`, `write_log`, writers, `flush`, `close` |
| 5041-5711 | `store/read.rs` | cards, folds, subscriptions, `read*`, pages, raw reads |
| 5714-5941 | `store/gate_delete.rs` | blobs, write gate, deletes, `index_epoch`, `root`, `cache_error` |
| 5944-6064 | parent | `Drop for Store`, `pub mod testing`, `sync_tree`, `needs_startup_check` |
| 6066-6476 | `store/tests.rs` | `mod tests` body |

fleet_updater.rs line map:

| Lines | Destination | Content |
|---|---|---|
| 1-1599 | parent | imports, config and target types, `FleetBackend`, caches, `FleetUpdater` and its impl |
| 1601-1636, 1713-1761, 1775-2164 | `fleet_updater/entries.rs` | apply timeout, `probe_target`, entry builders, ranks, actionable checks, results, entry resolution |
| 1638-1773 (two items) | parent | `probe_single_target`, `server_entry_id` (already `pub(super)`) |
| 2168-2364, 2615-2643 | `fleet_updater/targets.rs` | alias keys, deduplication and filters, SSH config hosts, `pen_member_target` |
| 2367-2610 | `fleet_updater/versions.rs` | OpenCodex role and sync parsing, platform strings, version text and bounded fetches |
| 2646-2682, 3254-3258 | parent | `RowKey`, `LiveFleetBackend`, `ScriptOutput` |
| 2684-3253, 3260-3483 | `fleet_updater/live_backend.rs` | `impl LiveFleetBackend`, `ScriptOutput` impls, Windows texts, OpenCodex plan helpers, install snapshots |
| 3485-4175 | `fleet_updater/live_backend_ops.rs` | `impl FleetBackend for LiveFleetBackend` |
| 4183-4508 | `fleet_updater/test_support.rs` | `pub mod test_support` body |
| 4510-6503 | `fleet_updater/tests.rs` | `mod tests` body |
| 6505-6507 | parent | `#[path]` `install_tests` |

pen_links.rs line map:

| Lines | Destination | Content |
|---|---|---|
| 1-159 | parent | imports, limits, `PenLinksConfig`, `PenMuxStats`, `FORGET_HOLD`, `UNKNOWN_MACHINE` |
| 162-585 | `pen_links/bindings.rs` | `Refusal`, binding store, `Bindings`, `IdentityAlerts`, `identity_alert`, `Trust`, `Decision`, `decide` |
| 592-706 | `pen_links/transport.rs` | Pen binaries, transport futures, `PeerTransport`, `with_path`, `PenServiceTransport` |
| 709-867 | parent | hooks, `ActiveClientStreams`, observer guard, tracked client IO, machine errors, `PenCardSource` |
| 870-1065 | `pen_links/card_source.rs` | `PenCardConn`, `CardSource for PenCardSource`, `dial_path*`, `upgrade` |
| 1067-1923 | parent | interest, relay and mux state, `PenLinks`, `Member`, `impl PenLinks` head (constructors, observers, mux stats) |
| 1926-2186 | `pen_links/relay.rs` | relay traffic, paths, routes, drain, telemetry |
| 2189-2788 | `pen_links/machines.rs` | interest, working, hold/release, child and enabled machines, `sync`, `open_machine`, resolve, host status reads |
| 2795-3050, 3558-3645 | `pen_links/host_status.rs` | per-member status fetches, unlinked probes, `record_host_status`, `focus_pen_nodes` |
| 3052-3556 | `pen_links/mux.rs` | mux dial and fetch, legacy fetch, RPC guard and incarnations |
| 3648-3880 | `pen_links/usage.rs` | host usage, peer access, memory sync |
| 3884-4117 | `pen_links/fleet_rows.rs` | fleet relay usage and machine rows, `forget`, `trust` |
| 4121-4489 | `pen_links/reconcile.rs` | link reconciliation, idle eviction, `attach_link` |
| 4491-4882 | `pen_links/link_events.rs` | `on_link_*`, `on_card_*`, `on_rpc_*` callbacks and small member checks |
| 4886-5070 | `pen_links/peers.rs` | `restart_members`, `stop`, `alerts`, `resolve_peer` |
| 5075-5147, 5244-5247 | parent | `EnabledPeerTransport`, `ResolvedPenPeer`, `Drop for PenLinks`, `ProbeReservations` |
| 5150-5243, 5249-5553 | `pen_links/tasks.rs` | relay sampling, idle reaper, status monitor, unlinked probe loop, jitter, `member` |
| 5555-5557 | parent | `#[path]` tests |

Result: `store.rs` 2,097 lines, `fleet_updater.rs` 1,759, `pen_links.rs` 1,284; the largest new production file is
`fleet_updater/live_backend.rs` (802), then `store/recovery.rs` (720) and `fleet_updater/live_backend_ops.rs` (698);
`fleet_updater/tests.rs` 1,988 and `store/tests.rs` 408 (outside the file-size ratchets).

Verification of the move: an independent token check (a scratch script, not committed) splits the old and new files
into top-level items and inherent-impl methods, undoes only the listed edits (`pub(super)`, added `target:`,
`crate::service::` back to `super::` in fleet_updater children, module wrappers, re-export lines) and rustfmt's
trailing commas, and requires the multisets of items to be equal token for token (comments included), impl headers
equal, the order kept inside each file, inline module bodies equal, no raw `super::` left in child code, and all
string literals equal byte for byte.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_r3_w3_s9_store_mesh_split` | R3-W3-S9-STORE-MESH | this slice | see PR (2026-12-08) |

## Verification Proofs

Observed on `072822ca8` (goat2 `71ff7ddfb`), and re-run after the rebase onto `aeaafb29b` where marked (rebased):

- Token check (scratch `verify.py` against `origin/goat2`): `store` 227/227 items, 66 `pub(super)`; `fleet_updater` 158/158
  items, 69 `pub(super)`, 10 `crate::service::` paths and 2 doc links; `pen_links` 263/263 items, 57 `pub(super)`,
  15 targets, 4 `// reason: ... (moved unchanged)` comments on moved `#[allow(clippy::too_many_arguments)]` (CI Repo
  Hygiene reads moved lines as added); inline module bodies equal; string literals equal (364, 972, 87); RESULT OK for all three.
- `cargo test -p goat2-thread-store -p goat2-host-service -p goat2-host-mesh --lib -- --list` -> 659 tests at
  `71ff7ddfb` and 659 on this commit, the sorted name lists identical.
- `cargo test -p goat2-thread-store -p goat2-host-service -p goat2-host-mesh --lib` -> 657 passed, 0 failed, 2 ignored
  (thread-store 57, host-service 445 + 1 ignored, host-mesh 155 + 1 ignored).
- `cargo check -p goat2-host-service --features test-support` -> no warnings or errors.
- `cargo check --workspace --tests --locked` -> no warnings or errors.
- `cargo clippy -p goat2-thread-store -p goat2-host-service -p goat2-host-mesh --tests --no-deps -- -D warnings` -> clean.
- `cargo fmt --all --check` -> ok.
- `pnpm check:ratchets` (`node scripts/check-ratchets.ts`) -> pass (rebased: `rust-file-lines-over-5000` 6/6,
  `rust-file-lines-over-1000` 242/250; 243/250 before the rebase); `node --test scripts/lib/ratchets.test.ts` -> 11 passed.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `python3 scripts/check-layers.py --manifests` -> ok, 49 crates.

NOT RUN: full `cargo test --workspace` (only these three crates' code moved; the workspace compiles with tests);
Windows and macOS builds (no Windows target installed on this Linux lane machine; moved `cfg(windows)`/`cfg(unix)`
items in `store/file_identity.rs` and `fleet_updater/live_backend*.rs` keep their attributes and move with their callers'
visibility raised to `pub(super)`, and the token check shows them unchanged).

Review: Terra (gpt-6.1-terra xhigh), plan audit and code review in one read-only round on `20f2735ed`: APPROVE, no P0/P1.
One P2: `scripts/ratchets.json` still said 16 (the edit had not been saved); fixed (13 then, 6 after the rebase). Terra's own NOT RUN: Windows
check, tests, feature builds and the ratchet check (outside its read-only scope; all but Windows ran above). The plan audit
ran after the first build, on the same line maps.

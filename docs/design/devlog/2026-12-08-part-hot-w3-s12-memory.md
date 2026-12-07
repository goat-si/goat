# PART_HOT W3 slice 12: the dream.rs, service.rs and goat2-memory lib.rs splits

## Goal

The last three production Rust files over 5,000 lines, all in the memory crates, are cut into topic modules with zero
behavior change: `crates/goat2-host-memory/src/memory/dream.rs` (9,434 lines),
`crates/goat2-host-memory/src/memory/service.rs` (5,587) and `crates/goat2-memory/src/lib.rs` (5,104). All three
parents end under 5,000 lines, every new production module under 950, `rust-file-lines-over-5000` goes down by
exactly 3, `rust-file-lines-over-1000` does not go up, and tracing targets, public paths and the
`cargo test -p goat2-memory -p goat2-host-memory --lib -- --list` names stay the same.

## Baseline & Audit Evidence

- Baseline goat2 `b508347a57` (2026-12-08, after #4401 R4-BEKKO-OPT and #4402 W3 slice 9); rebased onto goat2
  `a69162f1b1` (#4403 W3 slice 8 and #4395 landed; neither touches the memory crates, which are byte-identical at both
  bases; only the ratchet ceiling conflicted) before the PR opened.
- Terra (gpt-6.1-terra xhigh) plan audit and code review: APPROVE, no P0/P1 (Review below).
- Observed facts that shape the edits (scratch Rust item lexer over the three files):
  - `lib.rs`: module declarations and imports, error and request types, `MemoryStore`, one 3,601-line
    `impl MemoryStore`, free helpers, and the 856-line inline `mod watcher_sync_tests`. No `tracing`
    calls and no `super::` paths outside the test module's `use super::*`.
  - `service.rs`: types, `apply_family_writes`, `MemoryService`, `rebuild_vectors_unlocked`, a 2,132-line
    `impl MemoryService`, policy-stamp helpers, a second `impl MemoryService` (tombstone ACKs), the ACK
    ledger helpers and a 2,707-line `mod tests`. 13 `tracing::` calls; 9 sit in moved code.
    3 `super::` paths sit in moved code (`super::context` twice, `super::labels` once).
  - `dream.rs`: constants, config and turn types, watermark and cursor stores, candidate extraction and
    verification, `MemoryDreamEngine` with two inherent impls (547 and 1,201 lines; the second holds the 924-line
    `run_transactional_dream`), schedulers, apply, maintenance, bullet parsing, sentence and token helpers,
    the claim gate, episodic shards, topic pages, L1 regeneration and a 2,939-line `mod tests`. 10
    `tracing::` calls, all in moved code; 1 `super::extract` path in moved code.
  - No `macro_rules!`, `module_path!`, `file!`, `line!`, `env!`, `include_str!`,
    `include_bytes!` or `#[path]` in any of the three files.

## Decisions

Method (the slice 2, 5 and 9 pattern, `2026-12-08-part-hot-w3-s9-store-mesh.md`):

- Cuts fall on whole top-level items, or whole methods of an inherent impl, with their leading docs, attributes and
  comments. Moved items keep their order inside each new file. A split inherent impl becomes one `impl X { ... }`
  block per child file with the same header; the parent keeps the remaining methods in the original block. When every
  method of an impl moves (the second `impl MemoryDreamEngine`), the block leaves the parent and the first child
  block keeps its leading lines.
- New files sit next to each parent: `dream/`, `service/` and, for the crate root, `crates/goat2-memory/src/`
  with a `store_` prefix. Each is declared with `mod x;` after the parent's imports, starts with `//!` topic
  docs and `use super::*;`. The parent re-exports a child with `pub use x::*;` when it holds `pub` items and
  `use x::*;` when it holds only private ones; children holding only impl blocks get no re-export. So
  `goat2_host_memory::memory::dream::*`, `goat2_host_memory::memory::service::*` and `goat2_memory::*`
  paths keep resolving.
- Moved private items, and private methods and associated items of moved inherent impls, become `pub(super)`
  (lib 17, service 26, dream 89). `pub`/`pub(crate)` items and trait impls are unchanged.
- Structs whose private fields another topic file or the tests read stay in the parent while their functions move (the
  compiler named them): `ParsedBullet`, `CachedTargetFile`, `MaintenanceOutcome`, `MaintenancePlan`,
  `TopicClaim` and `ParsedTopicSections` (dream). `VectorRebuildOutcome` and `rebuild_vectors_unlocked`
  stay in the service parent: only the test module reads them from outside the methods that call them, and a
  re-export used only by tests would warn in non-test builds.
- Moved `tracing::` calls get the target they had (`target: "goat2_host_memory::memory::dream"` or
  `"goat2_host_memory::memory::service"`), so `GOAT2_LOG` filtering is unchanged. Their `module_path`, file
  and line metadata follow the new files. Likewise `std::any::type_name` of a moved type now names its new module
  (for example `...::dream::candidates::CandidateFact`); nothing in the repository reads type names or tracing
  file/line/module metadata of these items, so the split changes no observable behavior beyond that diagnostic
  metadata.
- Moved `super::` paths (one level up from the parent, `crate::memory`) become `crate::memory::`.
- Inline test modules move whole to `dream/tests.rs`, `service/tests.rs` and
  `crates/goat2-memory/src/watcher_sync_tests.rs` (body dedented one level, except lines inside multi-line string
  literals; rustfmt then rejoined a few lines the dedent made fit), with the attributes kept on the `mod x;`
  declaration, so module paths and test names are unchanged.
- The two moved `#[allow(clippy::too_many_arguments)]` lines get a `// reason: ... (moved unchanged)` comment,
  since Repo Hygiene reads moved lines as added.
- Ratchets: `rust-file-lines-over-5000` 4 -> 1 on `a69162f1b1` (6 -> 3 on `b508347a57` before the rebase; the one
  file left is slice 11's, and it reaches 0 when that lands). `rust-file-lines-over-1000` drops from 242 to 239 (ceiling stays 250): the
  three parents were over 1,000 and no longer are, and no new production file reaches it.

lib.rs line map (baseline lines; leading docs and comments go with the item):

| Lines | Destination | Content |
|---|---|---|
| 1-349 | parent | module declarations, imports, `MemoryError`, configs and requests, outcomes, `MemoryStore` |
| 350-419 | parent | `impl MemoryStore` head: `open`, `open_with_config`, epoch and accessors |
| 421-1101 | `store_files.rs` | `list_files`, `read_file`, `write_file`, `write_file_v2`, `remove_file` |
| 1103-1783 | `store_history.rs` | history runs, external changes, `revert_run` |
| 1785-2508 | `store_remember.rs` | `remember`, episodic appends and pruning, `forget*` |
| 2510-2709, 3674-3949 | `store_search.rs` | search, index and vector rebuilds, sources, L1 context, prompt previews; entry, conflict and disk scans, reindex helpers |
| 2711-3275 | `store_sync.rs` | version vectors, ops, peer acks and status, remote ops and their helpers |
| 3277-3672 | `store_snapshot.rs` | snapshots and chunks, GC and compaction, budget and status snapshots |
| 3952-4247 | parent | free helpers, `DiskMutationTracker`, expired-shard collection |
| 4249-5104 | `watcher_sync_tests.rs` | `mod watcher_sync_tests` body |

service.rs line map:

| Lines | Destination | Content |
|---|---|---|
| 1-452 | parent | imports, constants, sync and policy errors, family writes, `MemoryService`, guard, `rebuild_vectors_unlocked` |
| 454-673 | parent | `impl MemoryService` head: open, settings hooks, session hooks, accessors |
| 675-809, 1530-1551 | `service/dreams.rs` | dream stage, L1 approvals, recovery, transactional and cycle runs, dream scheduler |
| 811-1031, 1618-1721 | `service/background.rs` | extractor, watcher and external changes, transactional scheduler, shutdown, `start_background` |
| 1033-1116, 1982-2322 | `service/store_ops.rs` | history, removal, `run_blocking`, files, families, remember, forget, prune, search, compaction |
| 1118-1462 | `service/semantic.rs` | semantic actions, Bekko download and prewarm, FTS and vector rebuilds, prompt previews, hybrid search |
| 1464-1488, 2324-2584, 2655-2879 | `service/sync.rs` | trusted peers, purge progress, sync hello/ops/acks/snapshots, the tombstone ACK ledger |
| 1490-1528, 1553-1616 | `service/notes.rs` | turn receipts, unified bot notes |
| 1723-1980, 2587-2643 | `service/policy.rs` | settings, ceilings, policy and withdrawal stamps, send fence, status watches |
| 2645-2653 | parent | `map_bot_notes_init_error` |
| 2881-5587 | `service/tests.rs` | `mod tests` body |

dream.rs line map:

| Lines | Destination | Content |
|---|---|---|
| 1-169 | parent | imports, child modules, constants, contradiction and supersede helpers, config and turn types |
| 170-292, 3679-3785 | `dream/stores.rs` | watermark store, `ensure_dir_no_symlinks`, cursor and cursor store |
| 294-612 | `dream/candidates.rs` | candidate kinds and facts, extractors, verification |
| 614-801 | parent | stage, leader oracle, running guard, `MemoryDreamEngine` and its constructors and accessors |
| 802-1249, 1252-1322 | `dream/cycle.rs` | `run_cycle*`, `store_last_report`, report and clipping helpers |
| 1324-1482, 5331-5420 | `dream/scheduler.rs` | dream scheduler, cancelled result, transactional scheduler |
| 1484-1920 | `dream/apply.rs` (parent keeps `ParsedBullet`, `CachedTargetFile`) | file items, conflict checks, target paths, classification, new facts, supersedes |
| 1922-2437 | `dream/maintenance.rs` (parent keeps `MaintenanceOutcome`, `MaintenancePlan`) | L1 demotion, prune and decay, maintenance plan, shrink gate |
| 2439-2697 | `dream/bullets.rs` | item and bullet parsing and rendering, pins, provenance |
| 2699-3242 | `dream/sentences.rs` | sentence splitting and signals, polarity, subjects, tag neutralizing, fact ids |
| 3244-3677 | `dream/tokens.rs` | dedup, conflict and grounding tokens, stopwords, character classes |
| 3787-3897 | parent | transactional options, results, staging types |
| 3899-4127 | `dream/claim_gate.rs` | `ClaimGateFailure`, `validate_claim_level_diff_gate` |
| 4129-4403 | `dream/recovery.rs` | incomplete-dream recovery, pending L1 approvals |
| 4405-5328 | `dream/transaction.rs` | `run_transactional_dream` |
| 5422-5725 | `dream/episodic.rs` | episodic pruning and shard parsing |
| 5727-6290 | `dream/topics.rs` (parent keeps `TopicClaim`, `ParsedTopicSections`) | fact keys, URL hosts, topic paths, topic sections, consolidation, rendering |
| 6292-6494 | parent | bounded L1, unified diff, hashing, atomic writes, commit options |
| 6496-9434 | `dream/tests.rs` | `mod tests` body |

Result: `dream.rs` 763 lines, `service.rs` 698, `lib.rs` 727. The largest new production file is
`dream/transaction.rs` (930, the single 924-line method), then `store_remember.rs` (730) and `store_files.rs` /
`store_history.rs` (687). Test files: `dream/tests.rs` 2,910, `service/tests.rs` 2,688,
`watcher_sync_tests.rs` 850 (outside the file-size ratchets).

Verification of the move: an independent token check (a scratch script, not committed) splits the old and new files
into top-level items and inherent-impl methods, undoes only the listed edits (`pub(super)`, added `target:`,
`crate::memory::` back to `super::`, `// reason: ... (moved unchanged)`, module scaffolding) and rustfmt's
trailing commas, and requires the multisets of items to be equal token for token (comments included), impl headers to
match, order kept inside each file, each test body equal to rustfmt of the dedented old body, no raw `super::` left
in child code, and all string literals equal byte for byte. A one-character change in a moved literal makes it fail.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_r3_w3_s12_memory_split` | R3-W3-S12-MEMORY | this slice | see PR (2026-12-08) |

## Verification Proofs

Observed on goat2 `b508347a57`, and re-run after the rebase onto `a69162f1b1` where marked (rebased):

- Token check (scratch `verify.py`, base pinned to `b508347a57`; rebased): lib 145/145 old units, 17 `pub(super)`, 2 reason comments, 436 literals; service 180/180, 26
  `pub(super)`, 9 targets, 3 `crate::memory::` paths, 672 literals; dream 248/248, 89 `pub(super)`, 10 targets,
  1 `crate::memory::` path, 1,582 literals; RESULT OK for all three.
- `cargo test -p goat2-memory -p goat2-host-memory --lib -- --list` -> 271 tests (207 + 64) at `b508347a57` and 271
  on this branch, the sorted name lists identical (rebased: 271, identical).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `node scripts/check-ratchets.ts` -> `rust-file-lines-over-5000` 3/3, `rust-file-lines-over-1000` 239/250 (rebased:
  1/1 and 239/250).
- `cargo test -p goat2-memory -p goat2-host-memory --lib` -> 271 passed, 0 failed (goat2-memory 207, goat2-host-memory 64) (rebased).
- `cargo check --workspace --tests --locked` -> exit 0 (rebased); its only warning is an unused `use super::*;` in
  `crates/goat2-host-cua/src/cua/driver/linux_env.rs`, already on goat2 and outside this slice.
- `cargo clippy -p goat2-memory -p goat2-host-memory --tests --no-deps -- -D warnings` -> clean (rebased).
- `cargo fmt --all --check` -> ok (rebased).
- `python3 scripts/check-layers.py --manifests` -> ok, 49 crates.

NOT RUN: full `cargo test --workspace` (only the two memory crates' code moved; the workspace compiles with tests);
Windows and Linux builds (this macOS lane machine has no other target; the split moves no `cfg(windows)`/`cfg(unix)` code
that a token check would not cover); rustdoc link generation.

Review: Terra (gpt-6.1-terra xhigh), plan audit and code review in one read-only round on `61e610e8c2` (pre-rebase,
identical memory sources): PLAN APPROVE, CODE APPROVE, no P0/P1. It re-ran the token check with the base pinned to
`b508347a57` (OK for all three), check-discipline (0 findings), the ratchets and `git diff --check`, and confirmed
explicit targets on all 19 moved tracing calls. One P2: "zero observable change" was too strong, since moved types'
`std::any::type_name` and tracing file/line/module metadata change; the Decisions now say so (nothing reads them). Terra's
NOT RUN: builds and tests (outside its read-only scope; run above), all-target builds, rustdoc, dynamic tracing checks.

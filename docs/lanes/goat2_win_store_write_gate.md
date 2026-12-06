# goat2_win_store_write_gate: write-path inventory (step 1)

Base: `origin/goat2_win_store_identity` at `682014fef59`. All `file:line` references are at that
commit. Docs only; no product code changes on this branch yet.

Revision 3 (step 2 GO): narrowed rename guarantee (#9, #10), recover_segments takes its own
first checked baseline (#9), the check-only option for outside writers is gone (#45-#48), and
coordinator decisions 1 (read-only open) and 2 (`Store::with_thread_write_gate`) are recorded below.

Revision 2 (inventory review DISAGREE, coordinator decision on offline replacement): adds the append
dirty mark (#51), global index metadata and maintenance (#52-#53), checks that run after a truncating
open (#9, #10, #18), the log identity check for sidecars (#37, #45-#47), the terminal marker as a folder
creation (#48), the public half-header helper (#3), the ungated create itself (#1), the order of the
settlement mark and blobs (#50), a table of handles that re-open by path, and the "Offline replacement"
section (decision B).

## Scope of this branch (coordinator decision 2026-12-05)

The branch closes the Windows gap plus these in-run gaps:

- the index row marked dirty before the identity check (#51, #50)
- checks that run after a truncating open (#9, #10, #18)
- sidecars that need the log identity check and the volume check (#36, #37, #45-#47, #30/#32)
- repair, fold and segment steps that re-open the log by path (the "Handles that re-open the log" table)
- the public half-header test helper (#3)
- the terminal marker file (#48)

Out of scope: detecting a file replaced while the host was down (see "Offline replacement").

## What the gate is today

At 682014fef59 the store checks only two kinds of path:

- **Creation** (`store.rs:2599-2652`): `volume_problem(threads/)` refuses before the intent row. Then
  `log::create_empty` makes an empty `goat.jsonl` (this create is itself not identity-checked; an
  identity can only be read once the file exists), and `file_identity(handle)` is read before
  `write_initial` writes a byte. The identity is recorded in `slot.log_file_id` (2669).
- **Append handle** (`Store::writer`, `store.rs:3919-3947`): every new append handle reads its identity
  (refuses with `LOG_IDENTITY_UNAVAILABLE` when it can't), and its length must equal `slot.len`. When
  `slot.log_file_id` is `None`, any identity is accepted and recorded (`is_none_or`, 3936).
- `check_recovery_head` (3166-3203) compares the identity on a read handle and fails closed. It
  writes nothing.

`log_file_id` lives only in memory. It is `None` for every slot made by `new_slot` (1533-1546): every
slot loaded at startup, every restored slot, and every slot right after a compaction swap (3312). So
inside one host run, after a restore or a compaction, the first `writer()` call trusts whatever file
is at the path. Every repair before that call (verify_tail, rewrite_hot) works on its own path-opened
handle that nothing checks, and the dirty mark (3811-3816) and blob writes (3819-3824) happen before
`writer()` runs at all (3840).

The policy refuses thread writes when the hot log identity can't be read, and that is broader than the
volume check: `file_identity` can fail on a local NTFS/ReFS volume where `volume_problem` passes
(`store.rs:1478-1483` lookup failure or injected fault, against `1487-1495`). So V alone is never a
complete gate for a thread write.

`Store::open` has no volume check. On an unsupported volume, startup still runs every repair and cache
write, and settlement appends (1377, 1437) fail `writer()`. Those appends use `?`, so **the whole
`Store::open` fails** whenever a thread on that volume has an active run or a pending start or title.

## How the search was done (re-runnable)

1. Every mutating fs call in the thread store:
   `rg -n "OpenOptions|File::create|create_new|\.append\(|\.truncate\(|set_len|fs::write|fs::rename|rename\(|remove_file|remove_dir|create_dir|fs::copy|write_all|sync_all|persist|hard_link" crates/goat2-thread-store/src`
   Test modules were dropped using `rg -n "cfg\(test\)" crates/goat2-thread-store/src`
   (store.rs tests start at 4950, log.rs 382, segment.rs 266, index.rs 370, blob.rs 387).
2. The gate: `rg -n "volume_problem|file_identity|LOG_IDENTITY_UNAVAILABLE|log_file_id|fn writer" crates/goat2-thread-store/src`.
3. Callers of every primitive that mutates: `rg -n "atomic_write|write_blob|segment::(write|rewrite_hot|list)|log::(verify_tail|open_append|create_empty|write_initial)|remove_dir_all|index\.(mark|upsert|delete|finish_rebuild|set_meta|maintain|maybe_maintain)" crates/goat2-thread-store/src/store.rs`,
   and every log handle: `rg -n "open_log_read\(|hot_lines\(|open_append\(" crates/goat2-thread-store/src/store.rs`.
   From there the call graph was followed by hand: `Store::open` -> rebuild_from_folders / load_row
   (create_committed) -> reconcile_restore_intents -> recover_startup -> verify_and_refold ->
   recover_segments + verify_tail -> apply_tail -> replay_folder / fold_after -> settlement append_locked
   -> sweep_trash; `ensure_ready` (first touch of every public read/write) -> verify_and_refold;
   `append*` -> append_locked -> dirty mark -> blobs -> write_log -> writer -> compaction_plan -> compact.
4. Anything outside the store that touches thread data:
   `rg -n "goat\.jsonl|LOG_FILE|card\.json|CARD_FILE|restore-staging|restore_thread_dir|restore-intent|\.trash-" crates --glob "!crates/goat2-thread-store/**"`,
   `rg -n -i 'thread_dir|thread_folder|tui_marker|join\("threads"\)|THREADS_DIR' crates --glob "!crates/goat2-thread-store/**"`,
   then `rg -n "create_dir_all|create_dir\(|File::create|create_new|OpenOptions|fs::write|rename\(|remove_file|remove_dir"`
   in each crate that hit (host-core thread_actions, host-assets, host-checkpoint, host-terminal,
   host-engines, host-store, dev_import, fork, merge-back key domain, search). Store API callers:
   `rg -n "\.create_thread\(|restore_thread_dir|restore_from_staged_dir|\.create\(&|put_blob\(|delete_seq\(" crates/goat2-host-core/src crates/goat2-host-store/src crates/goat2-host/src`.
   Tests, `goat2-parity` (a harness) and `#[cfg(test)]` blocks were excluded. The `pub mod testing` hooks in
   store.rs (4852) are compiled into the product unconditionally, so they are listed.

Gate vocabulary in the last column:
- **H** = read `file_identity` on the actual handle that will be mutated (or whose contents drive the
  mutation), **before the first mutation, including any mutation done by the open itself**. Refuse with
  nothing written when it can't be read, or when it differs from `slot.log_file_id` once one is
  recorded. Record it in the slot when it becomes the hot log.
- **LH** (log H, for sidecars) = before writing a sidecar, the thread's hot log must pass H under the slot
  lock (in practice `writer(slot)` succeeds, or a store API that runs it). A sidecar write is a thread
  write, so it is refused whenever an append would be.
- **V** = `volume_problem` refuses before anything is staged or written.
- **N** = no gate needed, with the reason.

## Inventory

### A. goat.jsonl itself (create, append, repair, rewrite)

| # | file:line | Operation | Handle / path | Gated today? | Gate it should have |
|---|---|---|---|---|---|
| 1 | store.rs:2635 (log.rs:46-48) | create empty goat.jsonl (create_new) | new handle on threads/<id>/goat.jsonl | **Creation: only V (2599).** The file exists before H runs (2636-2652); an identity can't be read earlier. A refusal leaves it to the cleanup in #22 | keep V; the create needs no earlier H because it writes no bytes, but it is only safe once #22 is fixed |
| 2 | store.rs:2653 (log.rs:52-68) | write header + thread.created | same handle as #1 | **Yes**: H on this handle before the first byte | keep |
| 3 | store.rs:2626-2631 | `fs::write` of half a header (crash-test step 3) | path, fresh file | V yes, H no. **Reachable from product builds** through `pub mod testing` -> `create_thread_stopping_after` (4906-4913), compiled unconditionally | needs a fix: put `testing` behind `#[cfg(any(test, feature = "testing"))]` (integration tests enable the feature), or give step 3 the same H as #2 |
| 4 | store.rs:3901-3910 via writer 3919-3947 | append batch (`write_all`) | cached Arc<File> from `log::open_append` (log.rs:373) | **Partly**: H on every new handle; first-seen trust when `log_file_id` is None (after restart / restore / compaction) | H, and inside a run never accept None: `log_file_id` must be set by the step that last verified the file (#6, #9, #10, #23). After a restart the first verified handle sets it (see Offline replacement) |
| 5 | store.rs:2861, 2882, 2918 | recovery_scan / recovery_boundary / append_recovery_decided open the writer before checking | same as #4 | same as #4 | same as #4 |
| 6 | log.rs:311-317 (`verify_tail` NewlineAdded) | **appends** `\n` | own read+write handle, `OpenOptions::read.write.open(path)` at log.rs:245 (opening does not truncate) | **No** | H on the log.rs:245 handle before the seek/write, plus V. Return the identity in `Tail`, and have later steps reuse this handle or compare against it (see "Handles that re-open the log") |
| 7 | log.rs:320-331 | creates sidecar `goat.jsonl.torn-N` (create_new; `torn_path` picks a free name) and writes the cut bytes | new path next to the log | **No** | V, and #6's H passes first so nothing is written for an unverified log. create_new does not truncate, so a check on the new handle needs nothing earlier |
| 8 | log.rs:332 | **truncates** the log (`set_len(frag_start)`) | the log.rs:245 handle | **No** | H as #6 (same handle, checked before #7) |
| 9 | segment.rs:229-264 via store.rs:1943 (`recover_segments`, interrupted-compaction redo) | **open with `create(true).truncate(true)` on the fixed name `goat.jsonl.partial` (240-244)**, copy header + tail, rename over goat.jsonl (254) | src: `File::open(path)` at segment.rs:233 (no identity); dst: the partial | **No** | V; H on the src handle (vs `slot.log_file_id` when recorded, else vs the handle verify_tail checked) **before the partial is opened**. The partial open must not truncate: open a unique name with `create_new` (as `atomic_write` does), read H on that new handle, then write. A leftover fixed-name partial is removed only by the startup cleanup (#19). At publication, under the slot lock and immediately before the rename, re-open goat.jsonl and check it still has the src identity, then rename and record the partial's identity (NTFS/ReFS keep the id across rename). This is **not atomic** against an outside process (see "Narrowed guarantee"). `recover_segments` runs **before** `verify_tail` (callers 1952/1960, 2080/2088, 2254/2256), so it takes its own first checked baseline: one handle, H read on it (compared with `slot.log_file_id` when recorded) before `hot_lines`, the checkpoint read or the rewrite use it, and no further path re-opens; it cannot lean on the later tail check |
| 10 | segment.rs:229-264 via store.rs:3306 (`compact` swap, under slot lock) | same truncating open + rewrite + rename as #9 | same | **No**; then sets `log_file_id = None` (3312), so the next writer trusts the first file it sees | as #9; record the partial's identity instead of None |
| 11 | store.rs:2470 (`sync_log` with no cached writer) | `log::open_append(path)` only to fsync | path-opened append handle | No | N for bytes (it writes nothing), but it fsyncs whatever file is at the path and then sets `synced_len`; route it through `writer()` (H) so the durability claim is about the checked file |

Callers of `verify_tail` (#6-#8), each an ungated repair site:

| # | file:line | Context | Gate |
|---|---|---|---|
| 12 | store.rs:1960 | `replay_folder` (startup load_row creating rows, rebuild, `apply_tail` refold, restore publish) | as #6 |
| 13 | store.rs:2088 | `rebuild_from_folders` (every folder on an index rebuild) | as #6 |
| 14 | store.rs:2256 | `verify_and_refold`: `recover_startup` (dirty/active rows) and `ensure_ready` (first touch in a process of **every** public read/write) | as #6; the identity it reads becomes `slot.log_file_id` |
| 15 | store.rs:1746 | `reconcile_restore_intents` (startup, published but unindexed restore) | as #6 |
| 16 | store.rs:2727 | `restore_thread_dir` on the **staged** log (repairs the staging copy) | V at restore entry (#23). Repairing the staging copy needs no comparison with the slot, but its identity must be readable, otherwise the published log has none |
| 17 | store.rs:2782 | `restore_thread_dir` on the **published** log | as #6; the id must equal the staged one (rename keeps it) |

Callers of `recover_segments` (#9): store.rs:1952 (replay_folder), 2080 (rebuild), 2254
(verify_and_refold). They are listed under #9 and not counted again.

### Handles that re-open the log by path (they drive repair, folding or segment boundaries)

These open a new handle by path after (or instead of) the checked one, so a file swapped between two
opens is used as if it were the checked file. Each must either reuse the checked handle or read H on
its own handle and compare it with the identity the step checked; and every rename/publish compares
again right before it happens. Recording an identity seen earlier is not enough.

| file:line | Handle | What its contents decide |
|---|---|---|
| store.rs:1832 (`create_committed`, from load_row 1620) | `open_log_read(path)` | whether a creating row is **abandoned** (its folder moved to trash, 1857) |
| store.rs:1873 via `hot_lines` at 1911, 1916 | `open_log_read(dir/goat.jsonl)` | hot_first, header_end, the cut offset for the #9 rewrite |
| store.rs:1923 | `open_log_read` | whether the cut line is a complete checkpoint (allows #9) |
| segment.rs:233 | `File::open(path)` | bytes copied into the new hot log (#9, #10) |
| store.rs:1961 | `open_log_read(path)` right after `verify_tail` (1960) | the whole fold of replay_folder (card, fold, health) |
| store.rs:2333 (`fold_after`) | `open_log_read(slot.log_path())` | lines folded after appliedSeq |
| store.rs:3252 via `hot_lines`, 3269 | `open_log_read(plan.dir/goat.jsonl)` (no slot lock) | segment boundaries and the bytes sealed into a segment (#18) |

Reads that only serve content (`read` 4223, `subscribe` 4274, `read_page` 4409, `read_raw` 4592,
4610) write nothing and are out of this inventory.

### B. Segments (sealed history sidecars)

| # | file:line | Operation | Handle / path | Gated today? | Gate it should have |
|---|---|---|---|---|---|
| 18 | segment.rs:116-153 via store.rs:3271 (`compact`, without the slot lock) | **open with `create(true).truncate(true)` on the fixed name `goat.<a>-<b>.jsonl.zst.partial` (128-132)**, compress, rename to the segment name (142) | src = `open_log_read` at store.rs:3269 (path, no identity); dst = the partial | **No** | V; H on the src read handle against `slot.log_file_id` before the partial is opened (a file replaced outside the store would otherwise be sealed into history and then swapped in by #10). Partial: unique name with `create_new`, H on it, then write; never create+truncate a fixed name. Check the src identity again under the slot lock at the swap (#10) |
| 19 | segment.rs:56-59 via store.rs:1906 (`list(dir, true)`) | delete leftover `goat.*.partial` | path | No | N: deletes only the store's own unfinished temp files; no new bytes |
| 20 | segment.rs:149, :261 | delete partial on failure | path | No | N: cleanup of its own temp file |

### C. Thread folder lifecycle (create, rename, delete, publish)

| # | file:line | Operation | Gated today? | Gate it should have |
|---|---|---|---|---|
| 21 | store.rs:2611 | `create_dir(threads/<id>)` | **Yes** (V at 2599) | keep |
| 22 | store.rs:2640-2651 | identity refusal cleanup: `remove_file(log)`, `remove_dir(dir)`, then **`index.delete` regardless** | n/a | **Bug**: delete the creation-intent row only when both removals succeeded (or the folder is gone). If removal fails, the row is dropped, a folder with an empty log stays, every retry of that id hits `ThreadExists` (2580), and a later rebuild reports it unindexed. Keeping the row lets the next start abandon it (`abandon_create`) |
| 23 | store.rs:2737 | **publish** restore: `rename(staged_dir, threads/<id>)` | **No** (`restore_thread_dir` has no V, never reads an identity, slot gets `log_file_id` None at 2790) | V at the top of `restore_thread_dir` (before 2708), and in the host before staging (#40). Read H on the staged log before the rename; after it, H on the published log must equal it; record it in the slot |
| 24 | store.rs:2733, 2738, 2757, 2811 | write / remove `.restore-intent-<id>` (atomic_write) | No | V at restore entry (new bytes in threads/, written before the publish) |
| 25 | store.rs:2711-2719 | retry pre-clear: rename an unindexed folder to `.trash-restore-*`, remove_dir_all | No | N: moves away and deletes, writes no thread bytes |
| 26 | store.rs:2745-2760 | restore rollback: rename to trash / remove_dir_all, remove intent | No | N: undo path |
| 27 | store.rs:1719-1735, 1761, 1767 | startup reconcile of a restore intent: rollback rename/remove; `persist_durable` (card.json + row); remove intent | No | V + LH for the persist (#30); N for the rollback |
| 28 | store.rs:4756-4761, 4822 | `delete_thread`: drop writer, `rename(dir, .trash-<id>-*)`, `remove_dir_all(trash)` | No | N: no log bytes, and identity doesn't matter because the whole folder goes. Refusing on an unsupported volume would leave the person unable to delete |
| 29 | store.rs:1857, 1810, 1795, 2058 | `abandon_create` rename, `clear_trash`, `sweep_trash`, rebuild removal of `.trash-*`/`.restore-staging-*` | No | N: deletes the store's own leftovers (abandon depends on `create_committed`'s read, see the re-open table) |

### D. Store sidecars and index rows

| # | file:line | Operation | Gated today? | Gate it should have |
|---|---|---|---|---|
| 30 | store.rs:2500 (fsutil.rs:75-104) `write_cache_inner` | `card.json`: temp file (create_new) + rename | No. Callers: persist 2231 (recover_startup), 2433 (ensure_ready), 2674 (create, after H), 3968 (flush); persist_durable 1761, 2794; write_cache 3882 (append), 4037 (backfill_launched_by) | V + LH: written only while the slot holds a `log_file_id` set by a checked step, so a fold read from an unverified log is never cached. No handle identity of its own (a new file every time) |
| 31 | store.rs:2606 | `index.mark(id, dirty, creating)` creation intent | **Yes** (after V 2599) | keep |
| 32 | store.rs:2512/2514 | `upsert` / `upsert_durable` of the card row | No (same callers as #30) | same as #30 |
| 33 | store.rs:4754, 4792; 1666, 1861, 2647 | `index.mark` on delete; `index.delete` (delete, missing folder, abandon, create refusal) | No | N: removes or marks rows for a folder being removed, no log bytes (see #22 for the 2647 ordering bug) |
| 34 | store.rs:2174 (index.rs:277) | `finish_rebuild` writes every rebuilt row + completion marker | No | V; rows only for threads whose log passed H in #13 (others are reported unindexed) |
| 35 | store.rs:1186-1191, 1212 (index.rs:63-174) | `Store::open`: `create_dir_all(threads)`, lock file, `cards.sqlite` open / remove_files + recreate | No | N per thread (no thread bytes, data-dir global). Open-mode decision below |
| 36 | store.rs:3819-3824 (blob.rs:659-687) in `append_locked` | `blobs/` create_dir + new blob file for large item text | **No**: written **before** `write_log`/`writer()` (3840), so a refused append leaves orphan blobs | LH (`writer(slot)` succeeds) before any blob; V |
| 37 | store.rs:4664-4673 `put_blob` | new blob in `blobs/` | No | V + LH under the slot lock (it already holds it at 4668) |
| 38 | store.rs:4924-4940 `sync_tree` (Windows opens every file `write(true)` to fsync) | fsync only | No | N: no new bytes, opening with write does not truncate |
| 51 | **store.rs:3811-3816** in `append_locked` (index.rs:248-258 INSERT ... ON CONFLICT UPDATE, synchronous=FULL) | **dirty mark of the card row for an ordinary append** (also settlement, recovery appends) | **No**: runs before the blobs (#36) and before `writer()` refuses at 3840, so a refused append leaves a durable dirty row and the next start reopens the thread | Order: `writer(slot)` (H, opens and checks, writes nothing) -> mark -> blobs -> `write_all`. That keeps the mark before any log byte (the durability rule) and refuses before the mark |
| 52 | store.rs:1215-1216 (index.rs:350-357) | `index.set_meta("epoch", ...)`: a new card index epoch on every open | No | N: global metadata of the card index (one row in `meta`, data-dir wide), points at no log and carries no thread bytes. Only the open-mode decision applies |
| 53 | store.rs:3983 (`flush` -> `maybe_maintain`), 3993 (`close` -> `maintain`), also index.rs:346 after `delete` (index.rs:191-213) | `PRAGMA incremental_vacuum` + passive WAL checkpoint | No | N: SQLite maintenance of the global index file; it moves pages and rewrites no row content, so no per-thread gate applies |

### E. Thread data written outside goat2-thread-store's API

| # | file:line | Operation | Gated today? | Gate it should have |
|---|---|---|---|---|
| 39 | host-core thread_actions/mod.rs:2547-2548 | `create_dir_all(threads)` before staging | No | V before it (host calls `goat2_thread_store::data_dir_volume_problem` or a new store `restore_precheck`) |
| 40 | thread_actions/mod.rs:2555-2561 -> `copy_dir_contained` 878-990 (create_dir_all 894, `File::create` **959**, `io::copy` **965**, sync 971) | **stages** the whole snapshot (goat.jsonl, segments, blobs, assets.json, uploads/) into `threads/.restore-staging-*` | No | **V refuses before staging** (nothing copied onto an unsupported volume). Staging copies need no comparison with a slot; #16, #17 and #23 check the published log |
| 41 | thread_actions/mod.rs:2563, 2574 | `remove_dir_all(staging)` on failure | No | N: cleanup |
| 42 | thread_actions/mod.rs:2601, 2609 | fallback restore (no thread-files): `self.create` + `self.append` | **Yes** via store create (#1-2) and writer (#4), with #51/#36 | keep |
| 43 | thread_actions/mod.rs:1927-1941 (`copy_dir_recursive` 1127-1139) | soft delete: copies the live folder (log included, by path) into `deleted-threads/<receipt>/thread-files` + bundle | No | N for the live log (it only reads it; the copy lives outside threads/). A restore later publishes these bytes, and #16/#17/#23 verify them |
| 44 | host-store store/mod.rs:506-514 | `restore_from_staged_dir` -> `restore_thread_dir` under the per-thread write lock | inherits #23 | inherits |
| 45 | host-assets assets/mod.rs:884-945 (`put_thread_blob`: create_dir blobs 905, create_new blob 910) and 778-796 (`write_index` assets.json, temp + rename) | writes `threads/<id>/blobs/*` and `threads/<id>/assets.json` | No | V + LH for the whole write: a sidecar write is a thread write, so it is refused when the log identity can't be read even on NTFS/ReFS. The write runs inside `Store::with_thread_write_gate` (decision 2), which holds the slot lock across the check and the write. A check-only call that releases the lock before the host writes is not enough and is not offered |
| 46 | host-assets assets/uploads.rs: `uploads_dir` 665-676, `write_record` 679-700, part file 974, blobs create_dir 1089 / 1787, `copy_exclusive` 2008-2032 (hard link or copy + rename), removals 885/1126/1186/1596/1901-1982 | uploads/ record, part files and blobs in `threads/<id>/` (drafts live in `<data>/<DRAFTS_DIR>`, not a thread folder) | No | V + LH for the writes, as #45; N for the removals |
| 47 | host-checkpoint checkpoint/mod.rs:600-618 (reverts) and 641-659 (`checkpoints/index.json`) | `is_dir(threads/<id>)` check, then **`create_dir_all(threads/<id>/checkpoints)`** + temp + rename | No | V + LH, as #45. Also a race: a delete between the `is_dir` check and `create_dir_all` **recreates `threads/<id>`** with no log (create_dir_all makes parents). Use `create_dir` on `checkpoints` only, so a missing parent fails |
| 48 | host-terminal terminal/service.rs:833 (`File::create_new(threads/<id>/.terminal-tui)`), removes at 779 and 1808 | **creates a new file in the thread folder** (the TUI fence marker) | No | V + LH for the create, as #45 (create_new fails if the folder is gone, so it cannot recreate one); N for the removals. **Windows:** `open_tui` returns `Err(Tui("start"))` under `cfg(not(unix))` (793-797), so the marker is never created on Windows today; the gate is needed for the in-run rule on Unix and for Windows if TUI support arrives |
| 49 | host-core core/fork/coordinator.rs:201, 469 | fork target: `host.create` (then actor appends) | **Yes** (#1-2, #4) | keep |
| 50 | startup settlement store.rs:1377, 1437 (`append_locked`), merge-back (`goat2-host-ports` key_domains/merge_back.rs through actor appends), every host actor/MCP append | appends through the store API | **Partly**: `writer()` (#4) checks, but **the dirty mark (#51) and blob writes (#36) run before it** | fix #51 and #36; settlement's `?` makes an identity refusal fail `Store::open`, so leave the row dirty and report the thread instead |

Checked and found to write no thread data: `dev_import.rs` (excludes `threads/`, `cards.sqlite`,
doc comment line 17), host-engines `codex.rs:22`, `claude.rs:38`, `sdk.rs:25`, `acp.rs:1952` (read-only
attachment resolvers), `core/mod.rs:1906-1921` (exists check), `goat2-host-search` (search.sqlite only,
derived), `fork/merge.rs` and `merge_receipt.rs` (no fs writes), `gate_log.rs` and `cua/desk.rs` fs
writes (all in `#[cfg(test)]`).

## Count

53 numbered paths (#1-#53), plus 7 log handles in the re-open table. The four groups add up to 53
(31 + 6 + 2 + 14).

- **31 need a new gate or a fix:** #1 (safe only once #22 is fixed), #3, #6-#10, #12-#18, #22-#24, #27,
  #30, #32, #34, #36, #37, #39, #40, #45-#48, #50, #51. #22 is the cleanup bug and #3 is the public test
  helper. The rest write, repair, move or publish thread bytes with no check, or with the check after
  the mutation.
- **6 are gated today:** #2, #21, #31, #42, #44 (by inheritance), #49.
- **2 are gated but trust the first file they see:** #4, #5.
- **14 need no gate:** #11 (no bytes, but should use `writer()`), #19, #20, #25, #26, #28, #29, #33, #35,
  #38, #41, #43, #52, #53.

## Offline replacement (coordinator decision B, 2026-12-05)

**Within one host run**, every write path checks the identity of the handle it mutates (the gates
above), and the identity recorded for a thread never goes back to None. **After a restart**, the first
file the store opens and checks at the log path is trusted and recorded as the thread's identity, the
same as Unix today.

This is an explicit, documented limit: **a goat.jsonl replaced while the host is down is not detected,
on any OS.** The identity is kept only in memory (`new_slot`, store.rs:1533-1546). Detecting an
offline swap would need a durable trusted identity, which is tracked as P2 in
[docs/backlog/P2.md, "Durable trusted thread-log identity across restarts"](../backlog/P2.md#durable-trusted-thread-log-identity-across-restarts).
That entry lists the rules it would need for creation, restore and compaction, where the id
legitimately changes.

## Narrowed guarantee (lane decision, step 2)

The gate detects stale or foreign files and files swapped between GOAT operations: every mutation
reads the identity of the handle it acts on (or that drives it) and compares it with the identity the
store recorded, and a rename/publish re-checks the destination immediately before it happens, under
the thread's slot lock. It does **not** give atomic exclusion against a concurrent process of the same
user that replaces `goat.jsonl` in the instant between that final check and the rename: renaming by
handle pins the source (the partial), not the destination entry, and the slot lock serializes only
GOAT. That process already has full access to the data folder. The window is kept as small as
possible (one identity read immediately before the rename, no other work in between).

## Coordinator decisions (step 2 GO)

1. **Store::open on an unsupported volume opens read-only, and read-only means no write at all**
   (coordinator resolution of review R1 P1-1). The volume is checked before anything else. The store
   creates nothing (no `threads/`, no lock file; an existing lock file is locked through a read-only
   handle), and never opens `cards.sqlite` at all, not even read-only or immutable (review R2 P1-3: another
   process may be writing it): the rows are always built in an in-memory index from the thread folders,
   reported as `IndexOutcome::Rebuilt { reason: "read-only, rows built in memory: cards.sqlite is not opened; ..." }`.
   Host upload maintenance (`uploads.sweep()`), draft uploads and upload staging take no write either
   (review R2 P1-1).
   No repairs, no settlement, no card.json, no trash sweep, no delete; every thread write is refused
   with the move hint; the host starts and host.diagnostics shows `dataDirVolume` once. What it left is
   in `StartupReport.untouched` (open) and `Store::untouched()` (first touches after open).
2. **Outside writers go through `Store::with_thread_write_gate(id, |dir| ...)`**, which holds the
   thread's slot lock with V + LH passed for the whole write and refuses with the same typed error.
   host-assets (`put_thread_blob`, `assets.json`), uploads, host-checkpoint and the terminal marker use
   it. Lock rule: the closure must not call back into the store for the same thread (the slot lock is
   not reentrant); tests bound each wired writer with a timeout so a re-entry fails instead of hanging.
   host-checkpoint: the current code is wrapped; rebase onto `goat2_checkpoint_deleted_thread` (cc-12)
   when it lands.

## Former open decisions (now decided above)

1. **Store::open on an unsupported volume.** Today it repairs, rewrites and caches as usual, then fails
   outright if any thread needs settlement. Options: (a) open with no repairs, rewrites, card/index
   writes or settlement, with threads readable and reporting the volume problem; or (b) refuse to open.
   (a) matches the "refuses writes" wording of the identity branch.
2. **Outside writers (#45-#48).** They need a store API that runs the log check under the slot lock.
   Either they call a store check before writing, or the store writes the file for them. #47's folder
   resurrection is a real bug either way.

## Step 2: what is implemented (branch head, stacked on 682014fef59)

Every inventory path marked as needing a gate now has one. The thread store does it itself; writers
outside the store go through `Store::with_thread_write_gate` (exposed on the host's `ThreadStore` seam).

| # | Path | Gate now | Test (file :: name) | 682014fef59 | Branch |
|---|---|---|---|---|---|
| 51, 36, 50 | append: dirty mark, blobs, bytes | `writer()` (H) runs first, then mark -> blobs -> `write_all` | thread-store tests/write_gate.rs :: a_refused_append_leaves_no_dirty_mark; a_refused_append_writes_no_blob | red | green |
| 4, 5 | append handle | never trusts a None identity; it is recorded only by a checked step (create, tail check, restore, swap) | covered by every test below; existing file_identity.rs suite | (behaviour change) | green |
| 6-8, 12-15 | verify_tail newline / .torn-N / truncate | one handle, opened without truncating; H read and compared before any repair; repairs only with a readable identity; read-only store leaves a pending repair | write_gate.rs :: a_tail_repair_is_refused_without_the_log_identity (first touch, startup recovery, rebuild; no-newline and torn) | red | green |
| 9 | interrupted-compaction redo (recover_segments) | own first checked baseline on one handle (before the tail check); unique `create_new` partial + H on it; destination identity re-checked immediately before the rename | write_gate.rs :: an_interrupted_compaction_is_not_finished_without_the_log_identity (index and rebuild) | red | green |
| 10, 18 | compaction segment + swap | one source handle checked against the plan's identity; unique `create_new` partials + H; swap only while the slot still has that identity, destination re-checked just before the rename; new file's identity recorded (never None) | write_gate.rs :: a_compaction_does_not_swap_a_replaced_hot_log; a_compaction_swap_records_the_new_files_identity | red, red | green |
| re-open table | create_committed, hot_lines, checkpoint read, rewrite source, replay fold, fold_after, compaction source | segments/tail/fold share one checked handle chain; fold_after compares its handle with the recorded identity | covered by the tail/compaction/restore tests | | green |
| 16, 17, 23, 24 | restore: staged check, publish, intent | V at entry; H on the staged log; the published log must have the staged identity, else rollback | write_gate.rs :: a_restore_is_refused_without_the_log_identity_or_on_an_unsupported_volume | red | green |
| 30, 32, 34 | card.json / row writes | LH (`writer()`) before writing; read-only store keeps caches in memory | write_gate.rs :: a_batched_card_write_is_refused_without_the_log_identity | red | green |
| 37 | put_blob | `with_thread_write_gate` | write_gate.rs :: put_blob_is_refused_without_the_log_identity | red | green |
| 50 | startup settlement | through the gate; a refusal leaves the thread unsettled and reported (`StartupReport.untouched`) instead of failing the open | write_gate.rs :: a_refused_settlement_does_not_fail_the_open; write_gate_api.rs :: a_refused_settlement_is_reported_untouched | red, n/a | green |
| decision 1 | read-only open on an unsupported volume | no repairs, settlement, card writes, trash sweeps or deletes; writes refused with the move hint; `StartupReport.readOnly` + `untouched` | write_gate.rs :: an_unsupported_volume_opens_read_only_and_touches_nothing; write_gate_api.rs :: a_read_only_open_reports_what_it_left_untouched | red, n/a | green |
| 22 | create cleanup | the creation intent is deleted only when the empty log and its folder were removed | write_gate_api.rs :: a_failed_create_cleanup_keeps_the_creation_intent; a_create_refusal_cleans_up_completely_when_it_can | n/a (new fault hook) | green |
| 3 | half-header helper | `testing::create_thread_stopping_after` and step 3 behind `cfg(any(test, feature = "testing"))`; product builds cannot reach it | compile-time (the crate's tests enable the feature) | | green |
| decision 2 | `with_thread_write_gate` | refuses like an append, the closure never runs on refusal | write_gate_api.rs :: the_thread_write_gate_refuses_like_an_append_and_runs_the_write_otherwise | n/a (new API) | green |
| 45, 46 | host-assets blobs + assets.json, uploads (record, parts, publish, discard, resolve, undo, settle, sweep) | every thread-folder write inside `AssetService::gated` (the gate is the first lock taken; nested writes on the same OS thread run inside it) | host-assets tests/write_gate.rs :: thread_folder_writes_are_refused_by_the_write_gate | red | green |
| decision 2 lock rule | no re-entry while the thread lock is held | each wired writer on its own thread with a 60 s deadline (fails, never hangs), including the upload PUT whose publish nests the index adoption | host-assets tests/write_gate.rs :: gated_writes_do_not_reenter_the_store | n/a | green |
| 47 | host-checkpoint index.json and reverts | through the injected thread write gate; `create_dir` on `checkpoints/` only, so a removed thread folder is never recreated | host-checkpoint checkpoint::tests :: checkpoint_files_go_through_the_thread_write_gate_and_never_recreate_a_removed_folder | red | green |
| 48 | terminal TUI marker | through the injected thread write gate (`create_new`; Windows never reaches it today, `open_tui` is unix-only) | host-terminal service::thread_write_gate_tests :: the_tui_marker_is_created_only_through_the_thread_write_gate | n/a (new hook) | green |
| 39, 40 | host restore staging | `ThreadStore::write_refusal` checked before anything is staged | host-core thread_actions::tests :: restore_refuses_before_staging_on_an_unsupported_volume | red | green |

"red" means I ran the test file against the 682014fef59 sources and saw it fail, each on its own assertion
(all 11 tests in thread-store tests/write_gate.rs failed there). "n/a" means the test needs an API or
fault hook added on this branch.

Review round 1 fixes (red at 6f9fe5b2b5c, green at the new head; thread-store tests/write_gate.rs and
write_gate_api.rs, host-assets tests/write_gate.rs):

| Review item | Fix | Test |
|---|---|---|
| P1-1 read-only open wrote the index | see decision 1 above | a_read_only_open_writes_nothing_in_the_data_folder (index present, index missing, empty folder; whole-folder bytes + mtime snapshot, index rows) |
| P1-2 upload body outside the gate | bodies stream into `<data>/upload-parts/` (not a thread folder), no lock held; publish moves them in under the gate; `put` refuses up front when the store refuses writes; stale parts swept there | a_thread_deleted_while_an_upload_streams_is_never_written_to |
| P1-3 unreadable identity accepted in the read/repair chain | on a writable store the tail check, the segments baseline and `fold_after` refuse when the handle's identity cannot be read (no fold, cache or row); only the read-only store reads without one | a_rebuild_writes_no_row_for_a_log_whose_identity_cannot_be_read |
| P1-4 create_committed ungated | the deciding handle's identity is read first; unreadable: folder and creation intent kept, reported | an_unfinished_create_is_kept_when_its_logs_identity_cannot_be_read |
| P1-5 publish/discard test hang | discard now waits for the gated publish (no race); the test asserts that ordering with bounded waits (300 ms "still blocked", 30 s joins). No production path waits on another thread while holding the gate (append_decided's callback runs under the host write lock, not the slot lock; append_recovery_decided's callback only builds events) | uploads.rs discarded_during_publish_removes_published_bytes |
| TUI marker removal | `remove_tui_marker` goes through the gate (refused: the marker stays) | the_tui_marker_is_created_only_through_the_thread_write_gate (extended) |
| first-touch report dropped | notes from first touches go to `Store::untouched()` | a_read_only_open_reports_what_it_left_untouched (clean cached torn thread) |

host-assets `files/tests.rs` `a_read_refuses_an_ancestor_swapped_for_a_link` is now `#[cfg(unix)]`
(it uses the unix-only `anchored` module and symlinks), so this crate's unit tests build and run on
Windows.

Rebase note: `goat2_checkpoint_deleted_thread` (cc-12, origin `6e32293c969`, not yet in goat2) changes
Proof (Windows, this PC, DESKTOP-7ITA50E): `cargo test -p goat2-thread-store` (all), `-p goat2-host-store`,
`-p goat2-host-assets --test write_gate`, `-p goat2-host-checkpoint --lib`, `-p goat2-host-terminal --lib`,
host-core restore/thread_actions filters: green. `cargo clippy --no-deps --all-targets -D warnings`: clean for
thread-store, host-store, host-checkpoint, host-search; host-core, host-terminal and host-assets fail on Windows only
on code this branch does not touch (engine-acp/claude/codex/sdk, html_render, files tests, terminal client.rs, the
`launcher` field), the same at 682014fef59. host-core merge-back dedupe tests and
`thread_turn_diff_reads_checkpoints_and_enforces_access_and_budget` (reads `HOME`) fail on Windows identically at
682014fef59 (checked by running them on the base sources). Windows CI probe: run 47489578721 on probe sha
7cfd8282239 (= 72a7cc15ea + a windows-latest workflow), all steps green; probe branch deleted.

the same two writers in `checkpoint/mod.rs` with the same "never recreate a deleted thread folder" fix.
Whichever lands second resolves the conflict by keeping cc-12's code inside `self.gated(...)`.

Round 1 proof (Windows PC DESKTOP-7ITA50E, head 1e9c76fce05): `cargo test -p goat2-thread-store` green;
`cargo test --no-fail-fast -p goat2-host-store -p goat2-host-assets -p goat2-host-checkpoint -p goat2-host-terminal`
ran to completion: all green except 7 host-assets unit tests in `files/` and `html_render/` (code this
branch does not touch), which fail identically at 682014fef59 with only the `#[cfg(unix)]` compile fix
applied (before that, this crate's unit tests did not build on Windows at all). All `assets::uploads`
unit tests pass, including `discarded_during_publish_removes_published_bytes`. host-core filters
(restore, thread_actions, upload, attachment, asset, tool_image, checkpoint, gate_log): green except
`thread_turn_diff_reads_checkpoints_and_enforces_access_and_budget` (reads `HOME`; same at base).
clippy `--no-deps --all-targets -D warnings`: clean for thread-store, host-store, host-checkpoint, host-search;
host-terminal, host-assets and host-core report nothing in files this branch changed (their Windows
findings are the existing ones). Windows CI probe: run 47496414620 on probe sha bed7850aca7 (sole parent
1e9c76fce05, adds only the probe workflow), all steps green; probe branch deleted. (Two earlier probe
attempts that checked the head out by sha, runs 47496269108 and 47496341745, were rejected by GitHub
before any job started.)

## Review round 2 delta (coordinator decision a)

Merged `origin/goat2_checkpoint_deleted_thread_r0` (865b1078732) into this branch, assuming the
landing order **checkpoint_r0 first, write_gate second** (merge 756b3148e4, parents a1881959aa6 and
865b1078732). The conflict in `checkpoint/mod.rs` and `tests.rs` is resolved by keeping R0's
`write_checkpoint_file` (non-recursive `checkpoints` create, typed `CheckpointWriteError::ThreadGone`
and `RestoreCheckpointError::ThreadGone`) and running it inside the thread write gate; a gate refusal
is the new `CheckpointWriteError::Refused` (`ThreadGone` when the folder is gone). Both test sets
are kept; R0's `deleted_thread` tests pass.

| Review R2 item | Fix | Test (red at 756b3148e4, green now) |
|---|---|---|
| P1-1 upload maintenance and drafts in a read-only data folder | `uploads.sweep()` returns at once when the store refuses writes; draft create, draft discard, draft publish and binding settlement take the data folder's refusal | host-assets tests/write_gate.rs a_read_only_data_folder_is_not_swept_and_takes_no_draft (whole data folder, bytes and times, upload-parts and the draft area included; sweep, then a draft create) |
| P1-2 staging before the thread's own gate | `put` checks the thread's own gate (volume and hot-log identity, `with_thread_write_gate` with no write) before anything is staged; a draft checks the data folder's refusal; publication repeats the check under the gate | an_upload_is_refused_before_staging_when_its_threads_gate_refuses (supported volume, `fail_file_id`, evicted writer: upload-parts never made) |
| P1-3 immutable index read | a read-only store never opens cards.sqlite; rows always in memory from the folders; the immutable path is removed | thread-store tests/write_gate.rs a_read_only_open_builds_rows_from_the_folders_and_never_reads_the_index (an index row whose folder is gone is not served) |


## Desk B bounce and review R1 delta (store lifetime after shutdown)

| Item | Fix | Test (red / green) |
|---|---|---|
| Desk B: `store.lock` outlived the host (Err(Locked) on reopen in 4 goat2-host tests) | the checkpoint and terminal write-gate closures hold the thread store weakly and refuse once it is gone (cc892307e4) | host-core `core::shutdown_tests::the_store_lock_is_released_while_a_service_with_a_write_gate_outlives_the_host` (red with strong gates) |
| Review R1 P1: an untracked end-of-run seal outlived its host and could capture the next host's work tree, publish a turn ref for the old run, or delete the next host's restore baseline ref | `CheckpointService` tracks its seal tasks. `CheckpointService::shutdown` starts no new seal, waits up to 10 s (`SEAL_SHUTDOWN_WAIT`), then stops the rest (cancelled and awaited). `Host::shutdown` calls it while the host still holds its store. Every seal side effect (capture/publish, restored-ref delete, index and marker writes) is fenced on the stop flag and a weak host-alive probe | host-core `core::shutdown_tests::a_seal_in_flight_at_shutdown_never_touches_the_next_hosts_refs_or_index` (seal held before its side effects, host shut down, new host opens the data folder and records a restored ref, old seal released): red with shutdown and fences disabled (the old seal published `turn/1` after the new host opened), green now |
| Worktree adoption `spawn_blocking` (untracked, up to 30 s) held the store strongly | holds it weakly and only while it reads the cards; adoption never writes the thread store | covered by the reopen tests above |
| Review R2 P1: `CheckpointService::after_run` could race `CheckpointService::shutdown` between the entry `closing` check and `seal_tasks` push (spawning/releasing a seal after `shutdown()` returned), and aborting `follow_up` on `SEAL_STOP_WAIT` detached `seal` | `seal_tasks` pairs `closing` and `tasks` under one mutex; `after_run` registers `follow_up` under that mutex before sending `registered_tx` (`seal` exits on `Err`), aborts both handles and clears `pending` if `closing` won, and `follow_up` holds an `AbortOnDrop` guard for `seal` | host-checkpoint `checkpoint::tests::after_run_racing_with_shutdown_never_spawns_an_untracked_seal` (red before fix, green now) |
| Review R2 P2: `segment::write` renamed the partial while `out` was still open | `drop(out)` before `fs::rename(&partial, &path)` (matches `segment::rewrite_hot`) | covered by `goat2-thread-store` compaction/write-gate suites |

Assets and uploads hold the store strongly through `AssetService`, but only inside request handlers and the tracked upload sweep. Each handler awaits its own `spawn_blocking` work, and every thread-folder write goes through that store's own write gate. So while such a write runs, that store still holds `store.lock`, no other host can open the folder, and the write cannot land in a folder another host owns.


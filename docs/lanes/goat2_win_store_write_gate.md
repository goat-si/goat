# goat2_win_store_write_gate: write-path inventory (step 1)

Base: \`origin/goat2_win_store_identity\` at \`682014fef59\`. All \`file:line\` references are at that
commit. Inventory only; no product code changes on this branch.

## What the gate is today

At 682014fef59 the store checks only two kinds of path:

- **Creation** (\`store.rs:2599-2652\`): \`volume_problem(threads/)\` refuses before the intent row, then
  \`log::create_empty\` makes an empty \`goat.jsonl\`, and \`file_identity(handle)\` is read before
  \`write_initial\` writes a byte. The identity is recorded in \`slot.log_file_id\` (2669).
- **Append handle** (\`Store::writer\`, \`store.rs:3919-3947\`): every new append handle reads its identity
  (refuses with \`LOG_IDENTITY_UNAVAILABLE\` when it can't), and its length must equal \`slot.len\`. When
  \`slot.log_file_id\` is \`None\`, any identity is accepted and recorded (\`is_none_or\`, 3936). That is
  trust on first use.
- \`check_recovery_head\` (3166-3203) compares the identity on a read handle and fails closed. It
  writes nothing.

\`log_file_id\` lives only in memory. It is \`None\` for every slot made by \`new_slot\` (1546): every slot
loaded at startup (load_row, rebuild), every restored slot, and every slot right after a compaction
swap (3312). So after a restart, a restore or a compaction, the first \`writer()\` call trusts whatever
file sits at the path. Every repair that runs before that call (verify_tail, rewrite_hot) works on
its own path-opened handle, and nothing checks that handle's identity.

\`Store::open\` has no volume check. On an unsupported volume, startup still runs every repair and cache
write, and settlement appends (1377, 1437) fail \`writer()\`. Those appends use \`?\`, so **the whole
\`Store::open\` fails** whenever a thread on that volume has an active run or a pending start or title.

## How the search was done (re-runnable)

1. Every mutating fs call in the thread store:
   \`rg -n "OpenOptions|File::create|create_new|\.append\(|\.truncate\(|set_len|fs::write|fs::rename|rename\(|remove_file|remove_dir|create_dir|fs::copy|write_all|sync_all|persist|hard_link" crates/goat2-thread-store/src\`
   Test modules were dropped using \`rg -n "cfg\(test\)" crates/goat2-thread-store/src\`
   (store.rs tests start at 4950, log.rs 382, segment.rs 266, index.rs 370, blob.rs 387).
2. The gate itself: \`rg -n "volume_problem|file_identity|LOG_IDENTITY_UNAVAILABLE|log_file_id|fn writer" crates/goat2-thread-store/src\`.
3. Callers of every primitive that mutates: \`rg -n "atomic_write|write_blob|segment::(write|rewrite_hot|list)|log::(verify_tail|open_append|create_empty|write_initial)|remove_dir_all|index\.(mark|upsert|delete|finish_rebuild)" crates/goat2-thread-store/src/store.rs\`.
   From there the call graph was followed by hand: \`Store::open\` -> rebuild_from_folders / load_row
   -> reconcile_restore_intents -> recover_startup -> verify_and_refold -> recover_segments + verify_tail
   -> apply_tail -> replay_folder (recover_segments + verify_tail again) -> settlement append_locked
   -> sweep_trash; \`ensure_ready\` (first touch of every public read/write) -> verify_and_refold;
   \`append*\` -> append_locked -> blobs -> write_log -> writer -> compaction_plan -> compact.
4. Anything outside the store that touches thread data:
   \`rg -n "goat\.jsonl|LOG_FILE|card\.json|CARD_FILE|restore-staging|restore_thread_dir|restore-intent|\.trash-" crates --glob "!crates/goat2-thread-store/**"\`,
   \`rg -n -i 'thread_dir|thread_folder|join\("threads"\)|THREADS_DIR' crates --glob "!crates/goat2-thread-store/**"\`,
   then \`rg -n "create_dir_all|create_dir\(|File::create|OpenOptions|fs::write|rename\(|remove_file|remove_dir"\`
   in each crate that hit (host-core thread_actions, host-assets, host-checkpoint, host-terminal,
   host-engines, host-store, dev_import, fork, merge-back key domain, search). Store API callers:
   \`rg -n "\.create_thread\(|restore_thread_dir|restore_from_staged_dir|\.create\(&|put_blob\(|delete_seq\(" crates/goat2-host-core/src crates/goat2-host-store/src crates/goat2-host/src\`.
   Tests, \`goat2-parity\` (a harness) and \`#[cfg(test)]\` blocks were excluded. The \`pub mod testing\` hooks in
   store.rs are compiled into the product, so they are listed.

Gate vocabulary in the last column:
- **H** = read \`file_identity\` on the actual handle that will be mutated, before the first mutation; refuse
  (nothing written) when it can't be read, or when it differs from \`slot.log_file_id\` once one is recorded;
  record it in the slot when it's the new hot log.
- **V** = \`volume_problem\` refuses before anything is staged or written.
- **N** = no gate needed, with the reason.

## Inventory

### A. goat.jsonl itself (create, append, repair, rewrite)

| # | file:line | Operation | Handle / path | Gated today? | Gate it should have |
|---|---|---|---|---|---|
| 1 | store.rs:2635 (log.rs:46-48) | create empty goat.jsonl (create_new) | new handle on threads/<id>/goat.jsonl | **Yes**: V at 2599, then H at 2636-2652 before any byte | keep |
| 2 | store.rs:2653 (log.rs:52-68) | write header + thread.created | same handle as #1 | **Yes** (identity read on this handle) | keep |
| 3 | store.rs:2626-2631 | testing hook \`create_thread_stopping_after\` step 3: \`fs::write\` half header | path, fresh file | V yes, H no; reachable only via \`pub mod testing\` (4906) | N for product (test hook); optional: put \`testing\` behind \`cfg(any(test, feature="testing"))\` |
| 4 | store.rs:3901-3910 via writer 3919-3947 | append batch (\`write_all\`) | cached Arc<File> from \`log::open_append\` (log.rs:373) | **Partly**: H on every new handle; TOFU when \`log_file_id\` is None (after restart / restore / compaction) | H, and close the TOFU gap: \`log_file_id\` must be set by the step that last verified the file (#6, #8, #9, #23), so \`writer()\` never accepts a None |
| 5 | store.rs:2861, 2882, 2918 | recovery_scan / recovery_boundary / append_recovery_decided open the writer before checking | same as #4 | same as #4 | same as #4 |
| 6 | log.rs:311-317 (\`verify_tail\` NewlineAdded) | **appends** \`\n\` | own read+write handle, \`OpenOptions::read.write.open(path)\` at log.rs:245 | **No** | H on the log.rs:245 handle before the seek/write, and V; return the identity in \`Tail\` so the caller records it in \`slot.log_file_id\` |
| 7 | log.rs:320-331 | creates sidecar \`goat.jsonl.torn-N\` (create_new) and writes the cut bytes | new path next to the log | **No** | V before creating it (it is new bytes in the thread folder); H as in #6 runs first, so nothing is written for an unverified log |
| 8 | log.rs:332 | **truncates** the log (\`set_len(frag_start)\`) | the log.rs:245 handle | **No** | H as #6 (same handle, checked before #7) |
| 9 | segment.rs:229-264 via store.rs:1943 (\`recover_segments\`, interrupted compaction redo) | writes \`goat.jsonl.partial\` (create+truncate), copies header + tail, **renames over goat.jsonl** | src: \`File::open(path)\` at segment.rs:233 (no identity); dst: new partial | **No** | V; H on the src handle against \`slot.log_file_id\` when one is recorded; read the partial's identity before writing (refuse when unavailable) and hand it back so the slot records it (NTFS/ReFS keep the file id across a rename) |
| 10 | segment.rs:229-264 via store.rs:3306 (\`compact\` swap, under slot lock) | same rewrite + rename as #9 | same | **No**; then sets \`log_file_id = None\` (3312), so the next writer is TOFU | H on src vs \`slot.log_file_id\`; H on the partial before writing; record the partial's id instead of None |
| 11 | store.rs:2470 (\`sync_log\` with no cached writer) | \`log::open_append(path)\` only to fsync | path-opened append handle | No | N for bytes (writes nothing), but it fsyncs whatever file is at the path and then sets \`synced_len\`; make it go through \`writer()\` (H) so the durability claim is about the checked file |

Callers of \`verify_tail\` (#6-#8), each an ungated repair site:

| # | file:line | Context | Gate |
|---|---|---|---|
| 12 | store.rs:1960 | \`replay_folder\` (startup load_row creating rows, rebuild, \`apply_tail\` refold, restore publish) | as #6 |
| 13 | store.rs:2088 | \`rebuild_from_folders\` (every folder on an index rebuild) | as #6 |
| 14 | store.rs:2256 | \`verify_and_refold\`: \`recover_startup\` (dirty/active rows) and \`ensure_ready\` (first touch in a process of **every** public read/write) | as #6; the identity it reads should become \`slot.log_file_id\` |
| 15 | store.rs:1746 | \`reconcile_restore_intents\` (startup, published-but-unindexed restore) | as #6 |
| 16 | store.rs:2727 | \`restore_thread_dir\` on the **staged** log (repairs the staging copy) | V at restore entry (#23); repairing the staging copy needs no H against the slot, but the handle's identity must be readable (otherwise the published log has no identity) |
| 17 | store.rs:2782 | \`restore_thread_dir\` on the **published** log | as #6, and the id must equal the staged one (rename keeps it) |

Callers of \`recover_segments\` (#9), each an ungated rewrite site: store.rs:1952 (replay_folder),
2080 (rebuild), 2254 (verify_and_refold). They are listed under #9 and not counted again.

### B. Segments (sealed history sidecars)

| # | file:line | Operation | Handle / path | Gated today? | Gate it should have |
|---|---|---|---|---|---|
| 18 | segment.rs:116-153 via store.rs:3271 (\`compact\`, without the slot lock) | create \`goat.<a>-<b>.jsonl.zst.partial\` (create+truncate), compress, rename to the segment name | src = \`open_log_read\` at store.rs:3269 (path, no identity); dst new file | **No** | V; H on the src read handle against \`slot.log_file_id\` (a file replaced outside the store would otherwise be sealed into history and then swapped in by #10) |
| 19 | segment.rs:56-59 via store.rs:1906 (\`list(dir, true)\`) | delete leftover \`goat.*.partial\` | path | No | N: deletes only the store's own unfinished temp files; no new bytes |
| 20 | segment.rs:149, :261 | delete partial on failure | path | No | N: cleanup of its own temp file |

### C. Thread folder lifecycle (create, rename, delete, publish)

| # | file:line | Operation | Gated today? | Gate it should have |
|---|---|---|---|---|
| 21 | store.rs:2611 | \`create_dir(threads/<id>)\` | **Yes** (V at 2599) | keep |
| 22 | store.rs:2640-2651 | identity refusal cleanup: \`remove_file(log)\`, \`remove_dir(dir)\`, then **\`index.delete\` regardless** | n/a | **Bug**: delete the creation-intent row only when both removals succeeded (or the folder is gone). If removal fails, the row is dropped, a folder with an empty log stays, every retry of that id hits \`ThreadExists\` (2580), and a later rebuild reports it unindexed. Keeping the row lets the next start abandon it (\`abandon_create\`) |
| 23 | store.rs:2737 | **publish** restore: \`rename(staged_dir, threads/<id>)\` | **No** (\`restore_thread_dir\` has no V, never reads an identity, slot gets \`log_file_id\` None at 2790) | V at the top of \`restore_thread_dir\` (before 2708), and in the host before staging (#36). After the rename, read H on the published log (from #17) and record it in the slot |
| 24 | store.rs:2733, 2738, 2757, 2811 | write / remove \`.restore-intent-<id>\` (atomic_write) | No | V at restore entry (it is new bytes in threads/, written before the publish) |
| 25 | store.rs:2711-2719 | retry pre-clear: rename an unindexed folder to \`.trash-restore-*\`, remove_dir_all | No | N: moves away and deletes, writes no thread bytes |
| 26 | store.rs:2745-2760 | restore rollback: rename to trash / remove_dir_all, remove intent | No | N: undo path |
| 27 | store.rs:1719-1735, 1761, 1767 | startup reconcile of a restore intent: rollback rename/remove; \`persist_durable\` (card.json + row); remove intent | No | V for the persist (#30); N for the rollback |
| 28 | store.rs:4756-4761, 4822 | \`delete_thread\`: drop writer, \`rename(dir, .trash-<id>-*)\`, \`remove_dir_all(trash)\` | No | N: no new bytes in a log, and identity doesn't matter because the whole folder goes. Refusing on an unsupported volume would leave the person unable to delete |
| 29 | store.rs:1857, 1810, 1795, 2058 | \`abandon_create\` rename, \`clear_trash\`, \`sweep_trash\`, rebuild removal of \`.trash-*\`/\`.restore-staging-*\` | No | N: deletes the store's own leftovers |

### D. Store sidecars and index rows that point at a log

| # | file:line | Operation | Gated today? | Gate it should have |
|---|---|---|---|---|
| 30 | store.rs:2500 (fsutil.rs:75-104) \`write_cache_inner\` | \`card.json\`: temp file (create_new) + rename | No. Callers: persist 2231 (recover_startup), 2433 (ensure_ready), 2674 (create, after H), 3968 (flush); persist_durable 1761, 2794; write_cache 3882 (append), 4037 (backfill_launched_by) | V (a new file each time by rename, so a handle identity means nothing). It must not cache a fold read from a log whose identity was never checked: write only once the slot holds a \`log_file_id\` set by #6/#9/#4 |
| 31 | store.rs:2606 | \`index.mark(id, dirty, creating)\` creation intent | **Yes** (after V 2599) | keep |
| 32 | store.rs:2512/2514 | \`upsert\` / \`upsert_durable\` of the card row | No (same callers as #30) | same as #30 |
| 33 | store.rs:4754, 4792; 1666, 1861, 2647 | \`index.mark\` on delete; \`index.delete\` (delete, missing folder, abandon, create refusal) | No | N: removes or marks rows, no log bytes (see #22 for the 2647 ordering bug) |
| 34 | store.rs:2174 (index.rs:277) | \`finish_rebuild\` writes every rebuilt row + completion marker | No | V (rows derived from logs that #13 repaired without H) |
| 35 | store.rs:1186-1191, 1212 (index.rs:63-174) | \`Store::open\`: \`create_dir_all(threads)\`, lock file, \`cards.sqlite\` open / remove_files + recreate | No | N for logs (no thread bytes). Policy decision: \`open\` should learn the volume problem once and run in no-repair mode (see the end) |
| 36 | store.rs:3820 (blob.rs:659-687) in \`append_locked\` | \`blobs/\` create_dir + new blob file for large item text | **No**: written **before** \`write_log\`/\`writer()\` (3840), so a refused append leaves an orphan blob | run \`writer(slot)\` (H) before writing any blob; V |
| 37 | store.rs:4664-4673 \`put_blob\` | new blob in \`blobs/\` | No | V (no hot-log handle involved); if blobs must follow the log, H through \`writer()\` as in #36 |
| 38 | store.rs:4924-4940 \`sync_tree\` (Windows opens every file \`write(true)\` to fsync) | fsync only | No | N: no new bytes |

### E. Thread data written outside goat2-thread-store's API

| # | file:line | Operation | Gated today? | Gate it should have |
|---|---|---|---|---|
| 39 | host-core thread_actions/mod.rs:2547-2548 | \`create_dir_all(threads)\` before staging | No | V before it (host calls \`goat2_thread_store::data_dir_volume_problem\` or a new store \`restore_precheck\`) |
| 40 | thread_actions/mod.rs:2555-2561 -> \`copy_dir_contained\` 878-990 (create_dir_all 894, \`File::create\` **959**, \`io::copy\` **965**, sync 971) | **stages** the whole snapshot (goat.jsonl, segments, blobs, assets.json, uploads/) into \`threads/.restore-staging-*\` | No | **V refuses before staging** (nothing copied onto an unsupported volume). Staging copies need no H. The store's checks at #16/#17/#23 cover the published log |
| 41 | thread_actions/mod.rs:2563, 2574 | \`remove_dir_all(staging)\` on failure | No | N: cleanup |
| 42 | thread_actions/mod.rs:2601, 2609 | fallback restore (no thread-files): \`self.create\` + \`self.append\` | **Yes** via store create (#1-2) and writer (#4) | keep |
| 43 | thread_actions/mod.rs:1927-1941 (\`copy_dir_recursive\` 1127-1139) | soft delete: copies the live folder (log included, by path, no identity) into \`deleted-threads/<receipt>/thread-files\` + bundle | No | N for the live log (it only reads it; the copy lives outside threads/). Noted because a restore later publishes these bytes, and #16/#17 then verify them |
| 44 | host-store store/mod.rs:506-514 | \`restore_from_staged_dir\` -> \`restore_thread_dir\` under the per-thread write lock | inherits #23 | inherits |
| 45 | host-assets assets/mod.rs:884-945 (\`put_thread_blob\`: create_dir blobs 905, create_new blob 910) and 778-796 (\`write_index\` assets.json, temp + rename) | writes \`threads/<id>/blobs/*\` and \`threads/<id>/assets.json\` | No | V (outside the store; new bytes in the thread folder). Better: route through a store API that holds the slot lock |
| 46 | host-assets assets/uploads.rs: \`uploads_dir\` 665-676, \`write_record\` 679-700, part file 974, blobs create_dir 1089 / 1787, \`copy_exclusive\` 2008-2032 (hard link or copy + rename), removals 885/1126/1186/1596/1901-1982 | uploads/ record, part files, and blobs in \`threads/<id>/\` | No | V (same as #45) |
| 47 | host-checkpoint checkpoint/mod.rs:600-618 (reverts) and 641-659 (\`checkpoints/index.json\`) | \`is_dir(threads/<id>)\` check, then **\`create_dir_all(threads/<id>/checkpoints)\`** + temp + rename | No | V. Also a race: a delete between the \`is_dir\` check and \`create_dir_all\` **recreates \`threads/<id>\`** with no log (create_dir_all makes parents). Use \`create_dir\` on \`checkpoints\` only, so a missing parent fails |
| 48 | host-terminal terminal/service.rs:833 (\`File::create_new(threads/<id>/.terminal-tui)\`), removes at 779 and 1808 | TUI fence marker in the thread folder | No | N for logs (an empty marker; create_new fails if the folder is gone, so no resurrection). V is optional |
| 49 | host-core core/fork/coordinator.rs:201, 469 | fork target: \`host.create\` (then actor appends) | **Yes** (#1-2, #4) | keep |
| 50 | startup settlement store.rs:1377, 1437 (\`append_locked\`), merge-back (\`goat2-host-ports\` key_domains/merge_back.rs through actor appends), every host actor/MCP append | appends through the store API | **Yes** (#4), with #36's blob-before-gate gap | keep; but settlement's \`?\` makes an identity refusal fail \`Store::open\`. Leave the row dirty and report it instead |

Checked and found to write no thread data: \`dev_import.rs\` (excludes \`threads/\`, \`cards.sqlite\`,
doc comment line 17), host-engines \`codex.rs:22\`, \`claude.rs:38\`, \`sdk.rs:25\`, \`acp.rs:1952\` (read-only
attachment resolvers), \`core/mod.rs:1906-1921\` (exists check), \`goat2-host-search\` (search.sqlite only,
derived), \`fork/merge.rs\` and \`merge_receipt.rs\` (no fs writes), \`gate_log.rs\` and \`cua/desk.rs\` fs
writes (all in \`#[cfg(test)]\`).

## Count

50 numbered paths: 26 need a new gate or a fix (#22 is the cleanup bug; the rest write, repair, move or publish thread bytes with no gate) (#6-#10, #12-#18, #22-#24, #27, #30,
#32, #34, #36, #37, #39, #40, #45-#47); 7 are gated today (#1, #2, #21, #31, #42, #44 by inheritance,
#49); 3 are gated with the TOFU gap (#4, #5, #50); 14 need no gate (#3 product-unreachable, #11, #19,
#20, #25, #26, #28, #29, #33, #35, #38, #41, #43, #48).

## Decisions for the coordinator (not taken here)

1. **Store::open on an unsupported volume.** Today it repairs, rewrites and caches as usual, then fails
   outright if any thread needs settlement. Options: (a) open read-only (no verify_tail repair, no
   rewrite_hot, no card/index writes, no settlement; threads report the volume problem), or (b) refuse to
   open. (a) keeps threads readable, which matches the "refuses writes" wording of the identity branch.
2. **Where identity comes from after a restart.** It's in memory only, so the first verified handle of a
   process defines it. The smallest fix records the identity read by \`verify_tail\` (#6/#14) and by
   rewrite_hot (#9/#10) in \`slot.log_file_id\`, and \`writer()\` stops accepting None. Persisting it in
   card.json/the row would catch a replacement made while the host was down, but on NTFS a restore or
   copy legitimately makes a new id, so that needs its own rule.
3. **Outside writers (#45-#47).** Either each checks the volume, or they move behind a store API that holds
   the slot lock (#47's folder resurrection is a real bug either way).


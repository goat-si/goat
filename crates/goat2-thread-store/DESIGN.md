# goat2-thread-store — design and public API (lane A)

The per-thread folder store for GOAT 2 Part 1. Layout and events follow `docs/structure/20_data.md` and
goat2-design `prd-src/part1/storage.md`, `model.md`; all types come from `goat2-contracts`.
v1 rules this crate carries over are listed in `docs/PROVENANCE.md` (section goat2-thread-store).

## On disk

```
<dataDir>/
  store.lock                   exclusive lock (std File::try_lock); a second open fails with Locked
                               after waiting up to 1 s (a child mid fork/exec briefly shares the lock);
                               a dropped store unlocks explicitly, after its files and index close
  cards.sqlite                 card index (cache). WAL, synchronous=NORMAL, user_version = 1
  threads/<threadId>/
    goat.jsonl                 header {"v":1,"epoch":uuid}, then one LogLine per line {v, seq, at, type, ...}
    goat.<first>-<last>.jsonl.zst  sealed history of a compacted log (zstd, lines first..last, no header)
    card.json                  CardFile {"v":1,"card","fold"}, temp file + rename
    blobs/<itemId>-<8hex>.txt  one externalized item field, or a host attachment (put_blob)
    blobs/.pack-v1.gpk         item blobs of an idle thread, packed (src/store/cold.rs)
    goat.jsonl.torn-<n>        bytes cut by tail repair, kept for inspection
```

Thread ids are folder names: 1-128 of `A-Z a-z 0-9 . _ -`, not starting with a dot.

## Public API (Rust, synchronous; the host calls it from spawn_blocking)

```rust
Store::open(data_dir, StoreOptions) -> Result<(Store, StartupReport)>
store.create_thread(Option<ThreadId>, ThreadCreated) -> Result<ThreadCard>
store.append(&ThreadId, Vec<LogEvent>) -> Result<Appended>      // lines, card and fold after the append
store.card(&ThreadId) -> Result<Option<ThreadCard>>
store.fold(&ThreadId) -> Result<Option<Fold>>        // queued / held inputs, active run, open requests
store.find(&CardFilter) -> Vec<ThreadCard>                     // cwd, parent, status, kind, botId, projectId, archived
store.cards_after(Option<&CardCursor>) -> CardsRead            // changed cards, or every card + reset
store.subscribe_cards(Option<&CardCursor>) -> (CardsRead, Receiver<CardUpdate>)
store.read(&ThreadId, Option<&ThreadCursor>) -> Result<ThreadRead>
store.subscribe_thread(&ThreadId, Option<&ThreadCursor>) -> Result<(ThreadRead, Receiver<ThreadUpdate>)>
store.read_page(&ThreadId, before: u64, limit: u32) -> Result<Page>
store.read_raw(&ThreadId, after: u64, limit: u32) -> Result<Vec<String>>   // raw lines, also for unreadable threads
store.put_blob(&ThreadId, name_hint, bytes) -> Result<BlobRef>
store.read_blob(&ThreadId, &BlobRef) -> Result<Vec<u8>>
store.delete_thread(&ThreadId) -> Result<()>
store.flush() -> Result<()>          // batched in-run card writes; the host calls it on a timer
store.close() -> Result<()>
store.cache_error(&ThreadId) -> Option<String>
store.index_complete() -> bool       // false: the last rebuild could not index every folder
```

There is no call that reads every thread body. `find` and `cards_after` serve from the card set loaded
from the index. `append` refuses `thread.created` and `checkpoint` (the store writes those).

The experimental `recovery_scan` verifies a bounded `(L, U]` window (at most 512 records and
16 MiB) as a single snapshot under the slot lock: uncompacted logs are verified from seq 1 when
within those bounds, and compacted logs verify segment tiling across sealed `.jsonl.zst` segments
plus the active `goat.jsonl` while streaming any `.jsonl.zst` segments overlapping `(L, U]` with a
bounded per-line reader. Logs exceeding the bounds or currently compacting fail closed.
For merge-back admission, `recovery_boundary` and checked append rescan small uncompacted logs
under the slot lock; larger or compacted logs receive a bounded head check. This rescan is not on
the normal append hot path. Checked boundary and append refuse when the log's file identity cannot
be read (on Windows it is trusted only on a local NTFS or ReFS drive). These APIs do not
establish that a prior host and its detached admission tasks have stopped. They must not authorize a retry or negative recovery decision until the host
supplies that lifetime fence and connects it to durable receipt ownership.

Validation on append: one active run at a time; `run.accepted` / `run.finished` only for the active
run; `input.changed` only for a queued input; `child.started` only for an existing child whose card
names this thread as parent and that is not already running. Text bounds: titles 200 chars, request
summaries 200 chars, `child.reported` summary 8 KB; `input.accepted` text, `thread.created` and any
non-item event over 64 KB are refused (`PayloadTooLarge`; the host stores large input as an attachment first).

## Write protocol

1. Before any append, the thread's index row is committed with `dirty=1` (WAL, `synchronous=NORMAL`
   on macOS/Linux where `meta.unclean_boot_id` records the OS boot ID durably once at open and
   clears it on clean shutdown so an OS power loss/reboot automatically rebuilds `cards.sqlite` from
   canonical `threads/*/goat.jsonl` logs, while same-boot process crashes preserve the WAL intact;
   falls back to `synchronous=FULL` on platforms without a boot ID). Structural transitions
   (`create_thread`, `delete_thread`, `purge_connector_data`) continue to use `synchronous=FULL`.
   Canonical durability is always enforced by the thread journal (`goat.jsonl`).
2. The batch is written with one `write_all` and made durable before anything is published or
   `append` returns, in a run too. A reader's cursor must never pass a line a power loss could drop:
   startup settlement would reuse those seqs under the same epoch and the reader would resume with no
   reset. `run.started` is the send boundary: the host sends to the engine only after `append`
   returns. Only finished items are appended: `item.completed` with a non-terminal status (idle,
   pending, running, waiting) or a body still `streaming` is refused, so streaming deltas stay in
   memory and never become per-token syncs. One exception: an `approval_request` or
   `user_input_request` card with status `waiting` is accepted, because the card is final content
   and its open or answered state lives in `request.opened` / `request.resolved`. Durability is per thread (its own lock and file); on Apple
   the drive cache flush is shared across threads by group commit (`src/syncgroup.rs`: plain `fsync`
   of the file, then one `F_FULLFSYNC` that started after it); elsewhere `sync_data`. Measured with
   `examples/append_bench.rs` on an M5 Max: 3.8 ms per append for one thread; 20 threads appending at
   once 8.0 ms median, about 2,300 appends/s (one `F_FULLFSYNC` per append: 28 ms, 625/s).
   An `item.completed` may arrive after its run's `run.finished` (a background subagent finishing
   late): it is appended with its origin `runId`, counted, and placed by seq like any line. Only items
   of the active run count as restart evidence, and only an assistant message of the active run changes
   `latestAnswerExcerpt`, so a late item never replaces a newer answer (a late answer of the most
   recent run does not reach the card either).
   A steer the engine accepted (`input.delivered {as: steer, accepted}`) moves from `queuedInputs` to
   `steeredInputs` and stays there until the next `run.started`. If the engine later cancels it, the
   host appends a second `input.delivered {as: steer, declined}`: the input goes to the end of
   `queuedInputs` as a followup with the same id, text, source and attachments (v1 re-dispatches the
   same message). A declined steer that is still queued stays where it is; one that is neither queued
   nor in `steeredInputs` is refused. The checkpoint after `run.finished` can carry `steeredInputs`;
   it is not one of the fold keys a checkpoint must have, so older checkpoints stay usable.
   `run.finished.tokenUsage` of the active run sets the card's `contextUsage`; a run that finishes
   without it (including runs settled at a restart) keeps the last value.
   A steer has its own send boundary: `input.steering {inputId, runId}` (only for a queued input,
   only into the active run) is synced before the host calls `session.steer` and moves the input to
   `pendingSteers`. `input.delivered {as: steer}` settles it: accepted -> `steeredInputs`, declined
   -> front of `queuedInputs` with its original mode, refused -> dropped, unknown -> held behind
   `resend:<runId>`; a turn delivery for it is refused. `run.finished` (any outcome, so also the
   restart settlement) moves every pending steer into `resend:<runId>`: a host that dies in the send
   window gets resend-or-drop, never a second automatic delivery. The status stays `running` in the
   window; `pendingSteers` is not a required checkpoint fold key.
3. Not in a run, or when the status changes, or when a run ends, the card is published, card.json and
   the index row are written through, and then thread subscribers are notified. A failed log sync returns the
   error and poisons the thread: nothing is published, and the outcome stays uncertain until a reopen
   checks the actual tail. In-run card writes are batched until `flush`. Before a row is stored clean the log is synced
   through the card's `appliedSeq`; the row stays `dirty=1` while a run is active. card.json is
   replaced atomically but not synced: startup trusts the index row and refolds a bad card.json on
   rebuild. A failed cache write keeps the row dirty, does not fail the append, and shows in
   `cache_error`.
4. `run.finished` is followed by `checkpoint {card, fold}` in the same write; the checkpoint card has
   `appliedSeq` equal to its own seq.
4a. Caller events are limited to 64 KiB (`PayloadTooLarge`); the store's own `checkpoint` line is not,
   because it copies the fold: open requests (a runless one can embed its waiting `item`), queued and
   held inputs. Reading one is linear in its length: the tail check and reverse reads find its start by
   scanning back in 64 KiB chunks and then read it once, and a refold streams lines forward. Memory is
   a few copies of that one line while it is read and decoded (a snapshot also parses it as JSON to
   check the fold keys). Measured with 150 runless requests (~9 MB checkpoint, release build):
   `read_page` 4.6 ms, a `read` from seq 1 10.5 ms (`tests/large_checkpoint.rs`, ignored timing test).
   card.json and the index row hold the same fold and grow the same way, except the native agent
   history (C5-8, up to 256 entries), which only card.json and checkpoints carry. A line larger than
   the 1 MiB page or replay budget is still returned whole: a history page then holds just that line
   (`has_more` set), and a reader whose replay would include it gets a snapshot instead.
4b. A cancellation that is not written is not forgotten. When a batch that only cancels queued inputs
   (`input.changed {cancelled: true}`) fails for any reason but its own content, the thread is out of
   use, for reads too, also after an index or identity error that wrote nothing. The caller gets the
   original error, and every later error of the thread says that the message may still run.
   `recover_thread` writes the cancellation before the thread takes anything else and returns it in
   `settled`. An error on the way keeps the thread out of use. A thread whose tail was not checked yet
   stays unchecked instead, and its next use writes the cancellation. Two things are not repeated: a
   Stop (`startsRun: false`), because the settlement withdraws every open start anyway and keeps the
   message, and cancellations in a batch with another change, because that command failed as a whole.
   The list is in memory: if the process ends first, a restart goes by what reached the disk.
5. Create: row {dirty=1, creating=1} (FULL) -> mkdir -> goat.jsonl header + `thread.created` (sync) ->
   directory syncs -> card.json + row (creating cleared); the card is announced, with its cardSeq, only
   after that and with the thread lock held. Delete: row dirty=1 -> rename the folder to
   `threads/.trash-<id>-<hex>`; from the rename on the delete always completes in memory (card removed,
   subscribers told, callers waiting on the thread get ThreadMissing) and a failed directory sync or row
   delete is returned afterwards. The row is removed only after the rename is synced; otherwise the dirty
   row stays so the next start decides from what is on disk (folder gone: finish the delete; folder back
   after a power loss: keep the thread). The trash contents are removed only after the rename is synced;
   startup syncs the threads directory before it finishes a delete or clears leftover trash, and at the
   end of every start sweeps any `.trash-*` left over (a crash after the row delete, or a same-id
   create after a delete whose rename sync failed); a failed sync keeps the trash. Marking a create clears any cached card left on the row, and a
   `creating` row is never loaded from a cached card. Only one create per id runs at a time: a second
   one waits for the first, then returns ThreadExists if it succeeded or creates the thread if it
   failed; a folder that appears under it also gives ThreadExists.

Lock order: a thread's lock, then the thread map, then the shared lock (card set, index); the thread
map is never held while a thread lock is taken.

## Startup

1. Lock; open the index. A missing file, SQLITE_CORRUPT / NOTADB, a schema mismatch or a missing
   completion marker rebuilds it from the folders. Per folder: verify and repair the log tail, then use
   card.json if it belongs to this log (same id and epoch, appliedSeq not past the tail) and fold the lines
   after it, else replay the log; sync the log; `.trash-*` folders are removed. The rows and the
   completion marker are committed in one transaction, and the marker only when every folder was indexed.
   Folders that cannot be indexed are kept, listed in `StartupReport.unindexed`, and `index_complete()`
   is false for the session; the next start rebuilds again. I/O errors fail `open`.
2. Load every row (one per thread). The index epoch is new for every start.
3. Only rows marked dirty, creating or with an active run: verify the log tail, fold lines after
   `appliedSeq` (a card.json newer than the row is used first), sync the log, write the row. A
   `creating` row is abandoned (folder to trash) only when the create provably never committed: no
   folder, no goat.jsonl, or no newline-terminated first event line. Anything else (an invalid but
   complete header or first line, a newer version) is kept and reported corrupt. I/O errors while probing
   fail `open`, and so does any card.json read error other than a missing file (an invalid card.json
   is a cache miss). A dirty row without a folder is a finished delete. Both an abandoned create and
   a finished delete sync `threads/` before they clear trash or drop the row, because the row may
   cover an earlier delete whose rename was never synced; a failed sync fails `open` and keeps both.
4. Settle every active run: its open requests resolve `cancelled`, then `run.finished` is
   `interrupted` when the run reached the engine (`run.accepted`, an item or an engine request for
   it, not a resend request, or an accepted turn delivery) and `unknown` otherwise. An unknown run
   opens request `resend:<runId>` (kind resend) holding its undelivered inputs; it is never re-sent
   automatically.
5. `StartupReport`: threads, index outcome, logs opened, refolded, settled, repaired, abandoned creates,
   removed deletes, corrupt and unsupported threads, per-phase timings.

Every other thread is checked on first touch (append, read, card): tail verified and lines after
`appliedSeq` folded. When the start could not settle a thread (its log's identity could not be read),
that touch settles it first, before it returns or writes anything. If it cannot, it returns the error
and the next touch tries again, so no reader has a cursor from before the settlement. These lines are not
in `StartupReport.settled`.

Tail repair touches only a demonstrably incomplete tail: trailing bytes made only of NUL (zero-filled
growth) and an unterminated last line whose JSON ends early (a torn write). They are copied to
`goat.jsonl.torn-<n>` and cut. A complete unterminated last line that is the next valid line gets its
newline (also for v > 1). A complete line that is invalid, has a seq gap or a syntax error before its
end, terminated or not, is `CorruptLog` and the file is left as it is. A write error poisons the thread
until the store is reopened. A goat.jsonl replaced or truncated outside the store while it runs (the
store keeps appending through its open file) is shorter than the store wrote: `read`, `read_page`,
`subscribe_thread` and `read_raw` report `CorruptLog` ("goat.jsonl is shorter than the store
wrote") rather than an I/O error (`read_raw` checks unsupported threads too). The thread then stays
corrupt and refuses appends until the store is reopened, so nothing more goes to the removed file; a
restart reads the file as it is.

Append handles are bounded: at most `max_open_logs` (128) thread logs keep one open, the least
recently appended is closed, so file descriptors do not grow with the thread count (a 256 soft limit
broke appends for a host with a few hundred threads). A thread whose handle was closed reopens it on
its next append and first checks the file against what the store wrote: its length must equal what
the store wrote and it must be the same file as before: on Windows the file id,
on unix device and inode, plus the birth time (statx) and on Linux the inode generation
(FS_IOC_GETVERSION) where the file system records them, because ext4 hands a freed inode number to the next file created, so a log deleted and written
again with the same bytes can come back with the same device and inode. Where a file system records
neither, only device and inode remain. Compaction's
own swap resets that. A mismatch is the same "replaced outside the store" quarantine as above, with
nothing appended. Each write holds its own handle reference, so closing one never waits on another
thread. The cap bounds the cached handles: while appends run, each also holds its own reference, so
open descriptors can exceed the cap by the number of threads appending at that moment. A handle of a
thread quarantined by a read stays cached (unused) until it ages out.

Format v1 rules (lane C freeze): a v1 line with an unknown `type` is skipped (the fold only advances
`appliedSeq`; reads leave it out; `read_raw` returns it). A line with `v > 1` stops the thread:
append / read / read_page return `UnsupportedEvent`, `read_raw` still works (but returns `Poisoned`
after a failed sync, like every other call).

## Fold (contract `Fold`)

input.accepted -> queue. input.changed: cancelled -> leaves the queue; text / mode / position edit the
queued entry. input.delivered accepted -> leaves the queue (a turn delivery for the active run counts as
reaching the engine; steer deliveries do not); declined -> stays queued and leaves the run's inputs;
unknown -> held under `resend:<runId>`. run.finished: run inputs still queued are delivered if the run
reached the engine, held if the outcome is unknown or a `resend:<runId>` request is already open,
else stay queued. Host contract for a run the engine could not start (start failure or a declined
start): append `request.opened {kind: resend, requestId: resend:<runId>, runId, summary}` and then
`run.finished {failed}`, with no per-input declined deliveries, so its inputs wait for resend or drop
instead of staying queued forever. The store refuses a resend request for the active run when it has
no inputs left to hold, and a turn-declined delivery once that request is open. A run with no inputs
(its only input was cancelled while the engine started) writes no request; the host writes no run for
it at all. A declined continuation is never resent and keeps its declined deliveries, with no
request. Pending steers of a run that fails to start join the same hold. A resend request
must use id `resend:<runId>` and name the active run, or repeat one that is already open (the host
repeats the store's own request after `run.finished {unknown}`). request.resolved for a resend
request: `resend` puts the held inputs back at the front of the queue, `dropped` discards them. Other outcomes on a hold (`cancel`, `expired`, `withdrawn`, values from newer builds) close it and discard its inputs; only `resend` requeues. Card counts: `openAsks` = open requests except `resend` and `usage_limit` (a usage limit shows only on the bot's needs-you strip); `openResends` = open `resend` requests, absent when 0. A `request.opened` of kind `secret` must carry `secret`, and no other kind may (refused).
child.started / child.reported track running children by id. Status: open request -> needs_you;
active run -> running; queued inputs -> queued; last run failed -> failed; else idle.

The card's `needsYouAt` is the earliest `openedAt` of counted asks and resends; it is absent
if any counted request has an unknown opening time. `lastActivityAt` is the latest user-source
`input.accepted`, `run.started`, or `run.finished` time. `latestRunCompletedAt` is the last
`run.finished` time; restart settlement uses restart time, not crash time. `lastSnoozeWakeAt` is
host-written through `thread.changed`. Absence on cards and checkpoints cached before C5-2c means
unknown; consumers use conservative fallbacks.

Native agent history (lane C C5-8, `Fold.nativeAgents` / `nativeAgentsTruncated` /
`nativeAgentsFrom`): every `item.completed` with a `subagent` body, late items after its run's
`run.finished` included, updates one entry per (driver, subagentId): runId, status, title (the item
title) and task (the prompt), both clamped to 200 characters, childThreadId and last seq/at; first
seq/at stay. The body names no model, so `model` stays absent. The driver is the body's slug when it
parses as a driver, else the thread's engine-ref driver when the slug is its kind (`acpRegistry`);
an item with neither, an empty or overlong id, or a non-RFC 3339 line time is left out. `run.finished`
turns the run's idle/pending/running/waiting entries into `interrupted`. Only the newest 256 by
lastSeq stay; each eviction adds one (saturating) to `nativeAgentsTruncated`. `nativeAgentsFrom` is
1 for a thread folded from `thread.created`, and for a fold from an older build it is the seq of the
first line this store folds onto it (absent until then). The history is in card.json and checkpoints
but not in the index row's doc, so startup stays small: a slot loaded from an index row restores it
from card.json on first touch (card.json at the row's exact state), else replays the log; no
card.json or row is written before that restore.

Provider move (G16, lane C C5-24): `provider.switched` moves a started thread (an input, a run or an engine ref, the same test thread.changed uses)
to another provider instance. Append refuses it unless the new instance differs, `modelSelection`
names it, `from*` match the card's current instance and model, and nothing is in flight: no active
run, pending steer, starting input, resend hold or open resend request, no open engine request
outside a run (an agent's ask and a usage limit do not block; an unknown origin counts as the
engine's), and no other pending handoff.
Queued inputs stay for the new engine. The fold sets `card.engine.providerInstanceId` and
`modelSelection`, clears `card.engineRef` (the next `run.started` records the new session) and keeps
`Fold.pendingHandoff`, shown as `card.handoffPending`, until an `item.completed` handoff with the same
`contextHandoffId` and `ready` or `failed` arrives (append refuses a `pending` handoff item; a handoff
item with another id settles nothing). A failed handoff keeps the move. The store never settles a
pending handoff itself: it survives restarts, and the host finds it from the cards.
`provider.switched` is the one line written at v 2 (`LogEvent::line_version`; `LogLine::new` sets it), so a
reader without this fold stops at it instead of folding the next `run.started` under the old
instance. `line::decode` folds a line whose `v` is its event type's line version; any other line above
v 1 is a newer build's and stops the thread as unsupported, and a `provider.switched` at v 1 is
corrupt.

## Cursor contract

| Call | Condition | Result |
|---|---|---|
| read(None) | latest checkpoint whose raw fold has every Fold key, with <= 128 lines and <= 1 MiB after it | snapshot from the checkpoint + those lines |
| read(None) | no such checkpoint, whole log within the limits | every line |
| read(None) | otherwise | snapshot of the current {card, fold} at the head, no lines (history via read_page) |
| read(c) | thread missing | reset ThreadMissing |
| read(c) | other epoch / seq past the head | reset EpochChanged / InvalidCursor + read(None) |
| read(c) | seq == head | nothing |
| read(c) | (seq, head] <= 128 lines and <= 1 MiB | those lines |
| read(c) | otherwise | reset TooFarBehind + read(None) |
| read_page(before, limit) | limit 1..=512, before <= head + 1 | newest lines with seq < before, oldest first, at most `limit` and 1 MiB; hasMore |
| cards_after(c) | other epoch / past the max / before a deletion in this process | every card + reset EpochChanged / InvalidCursor / ThreadMissing |
| cards_after(c) | otherwise | cards with cardSeq > c |

Every thread read returns cursor (epoch, head). Subscriptions register their channel under the same
lock as appends, so nothing falls between replay and live. A full channel (1024) drops the subscriber;
the client resubscribes with its last cursor. A thread quarantined because its goat.jsonl was replaced
outside the store also drops its subscribers; a resubscribe returns `CorruptLog`.

## Compaction (PRD perf finding 9)

`goat.jsonl` only grows, so a long thread is compacted. Once the hot file holds more than
`StoreOptions::compact_bytes` (64 MiB) of lines, the next checkpoint the store writes after `run.finished`
is a cut: no run is active and the checkpoint carries the whole fold. The host's store runs the cut on a
background worker (`src/store/compact_queue.rs`); a store without one compacts inline.
A hot file is also cut once it holds more than 4 MiB of lines and more than half of them are checkpoint lines
this process appended since it opened or last compacted it (P0-02.4, GOAT 1 #3865). Each checkpoint copies the
whole card and fold and only the newest is current; with 256 native agents in the fold a copy is ~170 KB, so
a thread with ~1 KB runs grew ~135 KB per run up to 64 MiB of mostly superseded copies
(`tests/history_growth.rs`). zstd stores the near-identical copies in a few hundred bytes each. A swap
subtracts only the copies before its cut: checkpoints appended while the segment was written stay in the hot
file and stay counted. The count starts at zero when a process opens the thread, so after a restart such a hot file is cut once the new copies
outweigh what was there (or at 64 MiB). Threads whose runs carry more than their checkpoint never meet the
second rule.

1. Without the thread lock (the hot file only grows past the cut), the lines before the cut are
   compressed into `goat.<first>-<last>.jsonl.zst.partial`, synced, renamed to
   `goat.<first>-<last>.jsonl.zst`, and the directory synced. A failure before the rename changes
   nothing; a failed directory sync after it poisons the thread until a reopen reconciles it. A
   compaction starts only on a clean layout, and a delete of the thread waits until it ends.
2. Under the thread lock, `goat.jsonl` is rewritten as its header + the checkpoint + everything after it
   (`goat.jsonl.partial`, synced, renamed, directory synced); the writer is reopened and the offset
   hints dropped. A failed swap poisons the thread like a failed sync.
3. Segments and the hot file tile the seqs exactly: the first segment starts at 1, each starts right
   after the previous one, and the last ends right before the hot file's first line. Anything else is
   CorruptLog (fail closed, no file is deleted). The epoch and every seq stay the same, so cursors
   stay valid.
4. Recovery, when a thread's log is first opened (first touch, dirty-row recovery, rebuild): leftover
   `.partial` files are removed; a last segment that starts where the hot file starts means step 2 did
   not happen, and the swap is redone at seq `last + 1`, which must be a complete checkpoint.
5. A compacted log starts with that checkpoint instead of `thread.created`: a full replay (rebuild
   without card.json) starts from it, and a cached card older than the cut continues from it.
6. Reads: replay (`read` with a cursor) never decompresses; a cursor older than the hot file's first
   line gets reset `too_far_behind` with a snapshot. `read_page` pages back into the segments, newest
   first, decompressing one segment at a time and keeping the 1 MiB page budget; `read_raw` counts
   lines across segments and the hot file. Segments are read after the thread lock is released (they
   never change once written), and only the lines that end up on a page are decoded. Startup never
   touches segments; an append writes one only when it compacts.
7. Older builds that do not know segments would see a log that starts at a checkpoint and report it
   corrupt on rebuild: covered by the no-downgrade rule.

## Blobs

When an item line would exceed 64 KB, one field per item type moves to `blobs/`: user / assistant text,
reasoning text, plan markdown, file_change diffStr, subagent result, system_notice message, compaction
summary. The item keeps the first 2 KB and `ItemCompleted.blob` points at the full text. Before that,
a non-empty file change `patch` leaves the line (`patchOmitted: true`) and becomes the item's blob,
redacted whole through the unified-diff-aware secret ruleset and kept up to 256 KiB (over 256 KiB or
64 MiB it is not kept so a unified diff is never cut mid-hunk), and a command's or dynamic tool's
output leaves the line (`outputOmitted: true`) and becomes the item's blob instead (owner 2026-12-01): read WHOLE through the
shared secret ruleset (`goat2-secret-redaction`), so every rule sees all of its context (a quoted
secret whose closing quote lies megabytes later is still matched), then capped at 256 KiB, marker
included. An output over 64 MiB (`TOOL_OUTPUT_READ_MAX_BYTES`; a dynamic tool's strings and keys
counted) is not kept: no blob, `outputOmitted` stays, so no text the rules did not read is ever kept.
A command keeps its END (v1 `CommandOutputHub.ts` `persistedCommandOutput`): a cut one is
`[earlier output not kept]` then the tail, from a line start within 4 KiB; a tail an engine already
kept that way and that fits passes as it is. A dynamic tool keeps its START (v1 `WireProjection.ts`
detail limit): a cut one ends with `\n… output truncated`. A command's blob is that text; a dynamic
tool's is one JSON value, its strings and keys redacted and credential-named keys' values replaced, or,
when cut, a JSON string: a string output's start, or the start of any other value's JSON text. An empty
output (`""`, `null`) stays on the line. Tool items have no main-text field, so the two uses of the
one blob never meet: a tool item still over 64 KB without its output is refused, like any other item
with no blob field. `append` seals tool output before the thread's lock (`seal_tool_outputs`; the host
also does before its own locks); sealing under the lock again reads at most 256 KiB and changes nothing.
Blobs are written and synced before the line that names them. `read_blob` accepts exactly
`blobs/<name>` and opens it relative to the blobs directory without following symlinks.

## Measured startup (release, 1,000 threads)

`cargo run --release -p goat2-thread-store --example startup_bench -- --threads 1000` on an Apple M5
Max (18 cores, macOS, APFS), 41 lines per thread (19.2 MB of logs), 50 threads left mid-run:

| Case | open() | logs opened |
|---|---|---|
| warm, index present (median of 5) | 2.9 ms | 0 |
| after deleting cards.sqlite (median of 5) | 104 ms | 1,000 (tail check + sync) |
| unclean (50 open runs settled: 25 interrupted, 25 unknown) | 236 ms | 50 |

The unclean case is dominated by one F_FULLFSYNC per settled run (send-boundary durability).

## Provider changes before start (G9)

A `thread.changed` may carry `providerInstanceId` only with `modelSelection` and while
`fold.counters.inputs == 0`, `fold.counters.runs == 0`, and `card.engine_ref` is absent.
An accepted input counts even while queued. The fold applies the instance to the card;
replay and checkpoints use the same rule. The host derives the driver from the instance.
The instance must equal `modelSelection.instanceId` in the same event.

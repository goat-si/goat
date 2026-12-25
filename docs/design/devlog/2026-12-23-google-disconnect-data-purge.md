# Google Workspace disconnect: preview, confirmed purge, and outputs that never reach the disk

- Date: 2026-12-23
- Base: `36bf4da4acd609e4df58dda415a2ccac59828e5b` (`origin/goat2`)
- Branch: `feat/google-disconnect-data-purge`
- Work class: C4 (destructive, confirmed by a person, compliance driven)
- Requirement: Workspace AI Tools Addendum 2(d). Final decision of 2026-12-23: Option 2 (mandatory purge after
  confirmation) together with Option 3 (raw Google tool outputs are never written to disk).
- Test data: synthetic fixtures in temporary folders only.

## Outcome

1. A finished tool call of a Google Workspace connector is stored without its output, arguments or summary. The row keeps
   the tool name and the name of the connector it came from.
2. `POST /api/connectors/google-disconnect-preview` counts what a disconnect would remove and changes nothing.
3. `POST /api/connectors/google-disconnect-purge` with `confirmPurge: true` signs out, removes the data and uninstalls
   the connector. Without `confirmPurge: true` it answers 400 and changes nothing.
4. An expired or refused token never deletes anything. The snapshot reports `needsReauthOrDisconnectPurge: true`.

## Facts the design rests on

| Fact | Source | Consequence |
|---|---|---|
| History is an append-only JSONL log per thread, with older lines in zstd segments, tool outputs in `blobs/` or a blob pack, and copies of the card and fold in checkpoints, `card.json` and `cards.sqlite` | `crates/goat2-thread-store/DESIGN.md` | A purge rewrites files. Appending a "deleted" event would leave the text on disk |
| Every stored item passes `blob::prepare_item` | `crates/goat2-thread-store/src/blob.rs` | One place enforces outputs that never reach the disk |
| A client whose cursor has another epoch gets a reset and a new snapshot | `crates/goat2-host-ws/src/ws/replay.rs` | A new log epoch makes every client drop its cached copy, including clients that were offline |
| A fork reads its source's history only while the source has the epoch the fork recorded | `crates/goat2-host-ports/src/core/fork/history.rs` | Forks of a rewritten thread are relinked, or the person would lose history that must stay |
| An interrupted compaction is finished from its segment on the next open | `crates/goat2-thread-store/src/store/recovery.rs` | The purge must never leave an old segment beside a rewritten hot log |

## Which data is affected

The start of a thread's affected range is the `run.started` line of the first run that called the connector. Everything not
written by a person from that line on is removed.

The range spreads between threads, and is computed until nothing changes:

- a child, side chat or launched thread created by an affected thread after its start is affected from its first line
- a parent is affected from the `child.reported` line of an affected child
- a thread is affected from a message sent to it by an affected thread's agent after that thread's start
- a fork taken at or after the start is affected from its first line

A call is recognised from stored metadata: the connector marker written with the row, else the tool name
(`<id>_goat` as the server, in any form an engine writes). Connectors installed under another name are matched
through their catalogue preset.

| Kept | Removed or replaced by the tombstone |
|---|---|
| Messages, answers and choices written by a person | Assistant messages, reasoning, plans, to-do lists |
| Every line before the start, and every unaffected thread | Tool calls with input, output, summary and metadata |
| Line numbers, times, run boundaries, item ids | Compaction and handoff summaries, native subagent text |
| | Child tasks and reports, messages written by agents |
| | Request summaries, questions, notifications, goal and report text |
| | Automatic titles set after the start, card excerpt, native agent history |
| | Engine session references, engine item locators, blobs and attachments only removed rows used |

## Tombstone

The row keeps its id, order, time and type. Its text is `Removed when disconnected`, which every shipped client can already
draw. `nativeItemRef` becomes `{ driver: "goat-connector-disconnect", nativeId: "<connectorId>", strength: "strong" }`.
Clients that localise test `driver` and show their own text for `connectors.removedWhenDisconnected`
(English "Removed when disconnected", Korean "연결 해제로 삭제됨"). This uses an existing field, so no generated client contract
changes. Clearing the original reference also stops the host from reading the old output back from the engine.

## Order of a purge

1. Refuse unless `confirmPurge` is `true`, the connector is a Google Workspace connector and no other purge runs.
2. Compute the affected set. Write the journal `connector-purge/<connectorId>.json` (ids, sequence numbers and times only).
3. Sign out through the existing `revoke()`. A failure stops here with 409 and nothing is deleted.
4. Remove the connector's MCP server, so no new call can start.
5. Clear the engine session of each affected thread. This stops its run and drops the context held in memory.
6. Compute the set again, since a run may have added lines, and rewrite each thread.
7. Remove spill files, search rows, memory entries, receipts and snapshots of deleted threads.
8. Remove the connector record, tell clients, and delete the journal.

A failure after step 3 leaves the journal and answers `status: "incomplete"` with the threads that remain. Sending the same
confirmed request again finishes the work. The host also finishes a journal it finds at start, because the person
already confirmed it.

### Rewriting one thread

Under the thread's lock, with no active run and no compaction: rewrite each segment to a temporary file and rename it over the
same name, oldest first, then the hot log with a new epoch. Line numbers do not change, so after each rename the
folder is a valid log. Removed blobs are deleted last. A second pass finds blobs of removed rows by item id. Then the card and
fold are replayed, written through, and published.

## Outputs that never reach the disk (Option 3)

`prepare_item` and `seal_tool_output` drop the output, input, summary, title and metadata of a Google row, set `outputOmitted`
and write `outputMeta.googleConnectorSources: ["<id>"]`. The engine holds the raw output in its own session for the turn.

Restart and long conversations:

- Replay reads the same row shape it reads today for an output over the size limit (`outputOmitted` without a blob).
- The assistant's answer stays in the log until a disconnect.
- After a restart the engine resumes its session. If it no longer has the data, the model asks the connector again.
- Lines written before this change keep their blobs until the purge removes them.

## Engine session files (audit of 2026-12-23)

GOAT does not write these files, and Option 3 does not reach them. The question was whether a raw Google output lands in
them, whether the engine can be told not to write it, and whether a purge can remove it.

| Engine | Output in its own files | Mode without files | Removal |
|---|---|---|---|
| Codex 0.180.0 (ran) | Yes: `sessions/**/rollout-*.jsonl` and `thread_history_1.sqlite` with its WAL | `--ephemeral` left nothing. The thread cannot be resumed after an idle stop or restart | `thread/delete` removes the rollout and the rows. The bytes stay in the database until `VACUUM` and a WAL truncate, and those have no effect while another connection reads |
| Claude Code (code only) | Expected: `<config dir>/projects/<folder>/<session id>.jsonl` | `--no-session-persistence`, with the same loss of resume | By exact session id inside the config dir |
| Antigravity (code only) | `<profile>/antigravity-acp/brain/<uuid>/` | None found | By exact id inside the profile |
| Other ACP agents (code only) | Decided by the agent | None in the protocol | `session/delete` where advertised |
| OpenCode (code only) | Its database | None found | `DELETE /api/session/{id}` in v2 |
| Cursor | No location found in the code | Not known | Not verified |

Method for Codex: an isolated `CODEX_HOME`, a local fake model and a synthetic MCP server named `gmail` that returned a canary.
The canary was then searched for in every file of that home, before and after each step.

- NOT RUN: Claude Code, OpenCode and Cursor at runtime (not installed here), and Antigravity (needs a sign-in).

Consequences for the purge:

- Collect every engine session that a run at or after the start used, from `run.started`, `branch.switched` and the card.
- After the thread's own session has stopped, ask the driver to delete each one. Drivers without a proven way answer
  "unsupported".
- A file is removed only by exact session id, only below the driver's own folder, and never through a link.
- Codex database clean-up is best effort. A busy database is reported as remaining and never as removed.
- The result lists each engine session as `removed` or `remaining`. A remaining one does not undo the rest of the purge.
- The statement "raw Google data is never written to disk" is not true for engine files and must not be published.

## Not removed automatically (reported by the preview)

Text a person typed or copied, operating system backups, rotated and historical logs, engine session files that
could not be removed (see the audit above), files an agent wrote into a project, copies on other machines, and content an agent read from another thread with
GOAT's tools.

## Files

| Area | What it holds |
|---|---|
| `crates/goat2-contracts/src/google_disconnect.rs` | Connector ids, paths, request and answer types, recognition of a connector's rows, tombstone |
| `crates/goat2-thread-store/src/purge_rules.rs`, `store/connector_purge.rs`, `copied_log.rs` | Line rules, the rewrite of a thread folder, the log of a deleted thread's copy |
| `crates/goat2-host-connectors/src/google_ledger.rs`, `google_scope.rs`, `google_purge.rs` | The access record, the affected set, the journal and what outlives it |
| `crates/goat2-host-ports/src/google_disconnect/` | The disconnect itself, written against the `PurgeHost` trait |
| `crates/goat2-host-core/src/google_disconnect.rs`, `core/actor/google_purge.rs` | The host's side of that trait and the fence |
| `crates/goat2-host-ws/src/google_disconnect_http.rs` | Both routes on the local and the phone router, and the support flag |
| `crates/goat2-engine-{codex,claude,acp}` | Removal of one engine session |
| `crates/goat2-memory`, `goat2-host-memory`, `goat2-host-search` | Memory entries and search rows of affected threads |

Not touched: `apps/web`, `apps/mobile-*`, `catalog.rs`, `oauth/flow.rs`, `oauth/discovery.rs`, the AI transfer policy and the memory
harvester.

## Proof required

- Preview counts are exact and every file is byte-identical afterwards.
- A purge without confirmation leaves the connection and all files byte-identical.
- After a purge a byte search over the whole data folder, with segments and packs decompressed, finds no canary.
- User messages and unrelated threads are identical, and a fork of an earlier turn still shows its history.
- A failure at each rename leaves a readable thread, and a second purge finishes it.
- A refused refresh (`invalid_grant`), expiry and network errors delete nothing.
- A Google output never reaches the disk, and the thread reopens, replays and continues after a restart.
- Both routers require their scopes.

## Record

- `goat-discipline` and the `cxc` command are not installed on this machine. The rules in the brief were followed, and this file is the phase record.

## Revision 2 (after audit round 1, verdict FAIL)

Where this section differs from the text above, this section wins.

| # | Finding | Decision |
|---|---|---|
| P0-1 | Tool names miss connector calls in some engines | The gateway writes a durable ledger entry (thread, connector, time) before it forwards a `tools/call`, `resources/read` or `prompts/get`. If the entry cannot be written, the call is refused. The run is found by time. Names are used for older rows only, with the `<id>_tool` form added. OpenCode and unidentified ACP rows that name a Google connector stay tool rows. The preview counts threads it is unsure about in `uncertainThreads` |
| P0-2 | A leftover journal could delete unconfirmed data | The journal holds a phase, the confirmed threads and a last sequence number for each. A resumed purge never adds a thread and never passes that number. Install and sign-in for the connector are refused while a journal exists. A failed sign-out removes the journal durably before the 409 |
| P1-3 | Checkpoints | Replay from line 1 and regenerate every checkpoint from the first affected line on, with the new epoch. Mark the index row dirty first. Reset the slot's file identity, writer, offsets and hints |
| P1-4 | Copies beside the log | Delete `goat.jsonl.torn-*` of affected threads and `cards.sqlite.pre-rebuild.bak`. Turn on `secure_delete` for the card and search databases, then vacuum and truncate the WAL |
| P1-5 | Orphaned blobs | The journal lists the exact blob and attachment names before the first rename. The blob pack is rebuilt without them |
| P1-6 | Images reach the disk before `prepare_item` | The actor strips Google output before image ingestion. The store check stays as a second barrier |
| P1-7 | No admission fence | Hold the queue, then clear the session, then rewrite, then restore the previous hold state. Messages a person sends meanwhile wait in the queue. Events of the stopped session belong to an older generation and are dropped. The rewrite refuses a thread with an active run |
| P1-8 | Stores left out | Code cell results of affected threads are purged. Proactive briefings, artifacts, webhook deliveries, the external mailbox, channel outboxes, bot briefs and boards each get a named entry in `nonAutomaticLocations` |
| P1-9 | Memory selection | Select entries by thread and by time at or after the start. Keep entries marked `src:user`. Remove `.history` copies, vectors and the frozen `.sessions/<thread>.json`. Report merged pages that cannot be traced |
| P1-10 | A person's words | Remove an input only when an agent, a child or the system wrote it. Keep titles marked `Person` and answers to requests. Where the author is unknown (goal text), keep the text and report it |
| P1-11 | Parent range starts late | A parent starts at its first run that read, waited on or received a report from the child after the child's start |
| P1-12 | Relinking forks | The journal holds the old and new epoch of every rewritten thread before the first rename. Sources are rewritten first, then forks. A resumed purge reuses the same epochs |
| P2 | Marker name | `goat-connector-disconnect` |
| P2 | Deleted threads | Their recovery copies are removed and undo is lost. The preview says so in `affectedDeletedThreads`. Restore is refused during a purge |
| P2 | Child titles | Titles written by an agent are removed, including `thread.created.title` |
| P2 | Refused grant | A separate stored reason for `invalid_grant`. Expiry and sign-out do not raise the new flag |
| P2 | Uninstalled earlier | The six known ids and journaled ids are accepted without a registry record |

### Engine sessions: the five rules of 2026-12-23

1. **Only sessions GOAT created and that used Google data.** Ids come from `run.started`, `branch.switched` and the card of an
   affected thread, at or after its start. The home folder is never searched for candidates. An id that any unaffected thread
   also uses is kept and reported. A session GOAT imported from an engine's own history is never deleted. Test: one home with
   an affected GOAT session, an unaffected GOAT session and a session a person made in the CLI.
2. **Database clean-up.** `VACUUM` runs only with free space of at least twice the database size and only when no other
   connection holds the database. Otherwise the state is `pending_cleanup`, kept in the journal and tried again at start and
   when idle. No process is stopped for it.
3. **Engine memories.** Codex 0.180.0 lists `memories` as off by default. Its protocol has `thread/memoryMode/set` with `disabled`, and
   its binary contains the setting `disable_on_external_context`. NOT RUN yet: whether the switch keeps a session out of memory
   generation, and what a deletion leaves behind. Claude Code keeps auto memory in `<config>/projects/<project>/memory/`. A file
   GOAT cannot trace is reported.
4. **Confirmation text.** The preview carries `resetsAiSessionContext: true` and the number of engine sessions. Texts say that these
   threads start without their earlier AI context, and that session files persist until deleted. They are not called temporary.
5. **Proof.** Codex end to end here. Claude Code and Antigravity stay under `NOT RUN:` until they are checked on a Mac.

### Work order

1. Contract, outputs that never reach the disk, and the store rewrite, with failure injection at every rename.
2. Gateway ledger, affected set, journal and hold.
3. Routes, sign-out, memory, search and copies.
4. Engine sessions and the database clean-up.

## Revision 3 (after audit round 2, verdict FAIL with six blocking items)

All six fixes and the ledger change were adopted as the auditor proposed them. This section wins over the ones above. There is
no third plan round. The independent review of the final diff checks these points in code.

| # | Decision |
|---|---|
| B1 | Two durable phases. `confirmed`: fence the affected threads, stop their sessions, compute again until no thread is added. `fenced`: write the final threads, cutoffs, epochs and blob names. Only then is anything rewritten. Sign-in for the connector stays blocked in both phases |
| B2 | A purge fence of its own, durable, checked where a run starts, a permit is granted, a goal is controlled, the terminal UI opens, and a thread is forked, deleted or restored. A person's messages are accepted and wait. Messages from agents are refused. The queue hold is not used, so the person's hold setting never changes. The session is stopped through a purge path that settles forks, unconfirmed messages and pending steers, and records the system as the actor |
| B3 | A hook in the memory service discards queued extractions of fenced threads and waits for running ones before memory entries are selected. The harvester does not change |
| B4 | The actor learns from the ledger that a run called a Google connector. From then on, output, input and summary are left out of every tool row in that run whose server the driver did not identify. Muse rows that name a Google connector stay tool rows |
| B5 | A parent starts at its first run that was active at, or began after, the child's start |
| B6 | A durable mark records that a thread's session was opened in the terminal UI. Such a session is deleted only when all its turns are known to GOAT's log. Otherwise it is kept and reported |
| Ledger | An entry holds the thread's last sequence number and session generation, written before the call is forwarded. The start is the last `run.started` at or before that number. Time is for display and memory selection. Approved draft sends write an entry as well |

Also adopted: `pending_cleanup` lives in a file of its own and does not block sign-in. SQLite's own result decides whether the
database was free, never a process list. `VACUUM` is tested on a copy made by the exact Codex version. The preview
reports sessions of timed-out forks, sessions forked in the terminal UI, and other GOAT data folders that share the engine home.

## Revision 4 (after the final review of the code, round 1)

Two independent reviews of `a66cbdffe8` failed it with 7 P0 and 10 P1. This section wins over the ones above.

| Finding | Decision |
|---|---|
| A person's turn within a minute of a run counted as GOAT's | Codex needs a turn id GOAT logged. Time counts only for the copies a fork makes, against the source's runs. Claude's turn id now holds the prompt's uuid. Any other Claude message needs a run and the `entrypoint` of GOAT's own launch (`goat2`). What cannot be told is kept and reported |
| Codex databases in `sqlite_home` were skipped | All state folders of the instance are searched. An unreadable one is an error and is tried again |
| "Not found" counted as removed | It is reported as kept with `not_found`, because the home folder can have changed |
| Engine sessions of deleted conversations stayed silently | They are read from the recovery copy into the journal. A conversation only the ledger knows is in `uncertainThreads` |
| Every line of a deleted thread had the thread's creation time, so conversations it wrote to earlier lost their answers | The copy's own log is read, with its line numbers and times |
| Claude's question ids are the question | Question, option and answer keys get neutral names. A chosen answer goes, since its words are the agent's. Typed words stay |
| Claude reads long results back from `tool-results` | Such a row is stripped in every run of a thread that called a connector |
| A Google server under another name was not recognised | The gateway refuses it and names the catalogue connector |
| A planted child id could delete another Antigravity session | A child must be in GOAT's log and pass the same check, else nothing of that conversation goes |
| A fork or restore that had begun could pass the fence | Both hold a lock that the disconnect waits for after it wrote the fence |
| Uncertain threads and the result of a resumed purge were lost | The journal holds the first, and the next preview returns the second as `lastResult` |
| Saved long tool outputs stayed | `tool-output/<thread>` is deleted. Boards are named in the preview |
| The fence was open when the connector service could not start | A journal file then fences every thread |

### After round 2

| Finding | Decision |
|---|---|
| A resume that waited for a finished disconnect could start one nobody confirmed | Only a confirmation creates a journal. Two requests for one confirmation run once |
| A side chat could read its main thread while that was cleared | It is held with the main thread, and every start asks for the fence again when its engine is ready |
| An agent's account removal and a sign-out that failed half-way left no note | Every path writes the note first, and only a confirmed purge clears it |
| After a crash between two files, a chosen answer looked like a typed one | The journal keeps digests of the questions and the offered answers |

### Ordinary sign-out, and when new connections may open

Shipped phone apps still have a plain sign-out button, and they open new Google connections on one snapshot field alone.

- Only `POST /api/connectors/google-disconnect-purge` with `confirmPurge: true` deletes conversation data. Every other sign-out or
  removal deletes nothing and leaves a durable note.
- The note is `googleDataPendingPurge` in the connectors snapshot and in the sign-in status, which is also the answer to a sign-out. The
  removal answers `purged: false` and `remainingDataPendingPurge`. Only a confirmed purge clears the note. Signing in again does not.
- `googleDisconnectPurgeSupported` is true only when the host has the disconnect, `WsHost::google_ai_transfer_enforced` says that the
  AI transfer choice is enforced, and the client sent `clientCapabilities=googleDisconnectPreview`. The second is false until the
  policy lane implements it, so this host answers false to every client.

### Limits a person should know

- A plain sign-out is noted for a connector that is installed or was called, also when it may hold no data. The preview then says how much
  there is.
- Conversations on OpenCode, Muse and other ACP agents from before the access record began are listed as uncertain when they hold a tool row
  without a server name, whether or not Google was involved.
- A Claude session from before this change is deleted only if its transcript names what started each message. That field was not checked
  against an installed Claude Code.
- A Google server a person set up in an engine, outside GOAT, is not covered.

## Verification

Linux, synthetic data in temporary folders. Ran on 2026-12-23 and 2026-12-24.

| Check | Result |
|---|---|
| `cargo test` for all 22 changed crates, at `073f033014` | 10,599 passed, 0 failed, 20 ignored |
| Clippy with `-D warnings`, all targets, same 22 crates | Clean for 21. `goat2-engine-opencode` fails in `v1/session/tests/mod.rs`, which this branch does not change. Its library is clean |
| Real Codex 0.180.0 in a scratch home, local fake model | Passed. GOAT's session went, with its bytes in both databases. A session the person continued and one they made stayed |
| Seven `goat2-host` integration suites: core behaviour, fork, restore, provider | 429 passed |
| Formatting, parity, discipline, crate layers | Clean |
| Ratchets | Two fail. `goat2-host-src-lines` is 8001 of 8000 on `goat2` already. `host-core-src-lines` is 88186 of 88000. The base has 87765 and this change adds 421 |

After the last merge of `goat2` the tests of contracts, thread store, connectors, OAuth, the routes and the disconnect ran again
and passed. The full run was not repeated.

Both directions of the sign-out rule:

- Without confirmation: `an_ordinary_sign_out_deletes_nothing_and_says_so_until_the_disconnect` and
  `an_older_clients_sign_out_and_removal_delete_nothing_and_say_so`. Nothing is deleted, and the note is kept over a restart.
- With confirmation: the same two tests go on to the confirmed purge. The data goes and the note is cleared.

Final review: two independent reviewers (Opus 5.6, high). Round 1 failed with 7 P0 and 10 P1. Round 2 closed those and found 5 more
blockers. The confirmation of their fixes found 2, and the last one passed at `073f033014` with no open P0 or P1.

NOT RUN:

- Claude Code and Antigravity with a live, signed-in program. Their session formats come from the code. Check on a Mac what
  `entrypoint` Claude writes for a session GOAT starts, that the prompt's `uuid` is in the transcript, and that a deleted session is gone.
- OpenCode, Cursor, Muse and other ACP agents at runtime. GOAT cannot delete their sessions and says so.
- Whether `thread/memoryMode/set` keeps a Codex session out of Codex's own memories. GOAT sends it and Codex accepts it.
- macOS and Windows.
- The remaining `goat2-host` integration suites.
- Clients. No screen shows the preview, the tombstone in Korean or the pending state yet.

## 2026-12-25: Windows

Observed on Windows 11 at `9232afecb7`: a confirmed disconnect stopped with `os error 5` before it replaced `goat.jsonl`.
`Store::purge_connector_data` lent its read handle on the old log to `segment::replace_hot`, so the handle was still open at the
rename, and Windows does not replace a file that is open.

- **Fix.** The closure that writes the new log now owns the handle, so it closes when the copy ends, before the last identity check
  and the rename. The order of sync, check and rename is unchanged. `segment::rewrite_hot` (compaction) already did this. The
  identity check does not need the open handle. On Windows it compares the volume and the file id. On Unix it compares device and
  inode, plus the birth time and (Linux) the inode generation where the file system reports them, as compaction does.
- **Other renames in the crate, read in code.** Compaction, segment rewrite, blob pack and thread delete close their handles first.
- **Tests that could not pass on Windows, all of them so before this change.** Two canary scans read `store.lock`, which the open store
  locks (`os error 33`). They now check that it is empty. Two `read_after` tests ran a compaction or a delete on the thread of the
  read it has to wait for, and hung. The writer now has its own thread, and on Windows the tests check that it waits.

| Check on Windows 11 | Before | After |
|---|---|---|
| `cargo test --locked -p goat2-thread-store --test connector_purge` | 2 passed, 6 failed | 8 passed |
| `cargo test --locked -p goat2-host-core google_disconnect` | 3 passed, 9 failed, 1 ignored | 12 passed, 1 ignored |
| `cargo test --locked -p goat2-thread-store` | did not end (two tests hung) | 535 passed, 2 ignored |

NOT RUN: macOS and Linux for this change, and a disconnect in the packaged Windows app.

Independent review (Opus 5.6, high): passed with no P0 or P1. Its two P3 are fixed above and in the `read_after` tests. Open, from
that review and read in code only: `held_for_purge` releases the thread lock after it waited for a compaction, and the purge does not
look at `slot.compacting` again when it takes the lock. A cold compaction planned in between can make the purge fail on Windows, or
leave a segment with the old text. This was so before this change, on every system.


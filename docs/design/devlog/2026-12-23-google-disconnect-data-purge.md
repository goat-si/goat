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

| Area | Change |
|---|---|
| `crates/goat2-contracts/src/google_disconnect.rs` | New: ids, paths, request and response types, call recognition, tombstone helpers |
| `crates/goat2-thread-store/src/google_ephemeral.rs` | New: outputs that never reach the disk; two call sites in `blob.rs` |
| `crates/goat2-thread-store/src/store/connector_purge.rs` | New: line rules and the folder rewrite |
| `crates/goat2-host-store`, `goat2-host-search`, `goat2-host-core` | Additive trait method, search rows, client reset |
| `crates/goat2-host-ws/src/google_disconnect/` | New: routes, affected set, run and journal |
| `crates/goat2-client-core/src/contract_verify/http.rs` | Two phone routes with the connector scopes |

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

- `goat-discipline` is not installed on this machine. The rules in the brief were followed.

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

## Build record

### Work item 1: outputs that never reach the disk, and the rewrite of one thread

Done:

- `goat2-contracts` recognises the six connectors in every tool-name form the engines write, and holds the tombstone's marker
  and text.
- The store and the actor drop output, input, title, summary and metadata of a Google row. The actor does it before images
  are written.
- OpenCode (v1 and v2) and Muse keep a Google tool as a tool row whatever its name contains.
- `Store::connector_purge_files` lists the blobs to remove, `Store::purge_connector_data` rewrites the folder, and
  `Store::scrub_card_index` clears old pages from the card index.

Not reachable yet: nothing calls the three store methods until work items 2 and 3. A row whose tool name was lost still
keeps its output until the ledger signal (B4) exists.

**Correction, same day.** The first commit recognised `gmail.search` and rejected `gmail_goat.search`. GOAT gives every
connector's server the suffix `_goat` (`goat_mcp_provider_name`), so the barrier would not have worked for a real call. The
tests passed because their names were invented. Now only names with the suffix count, one constant is used by both sides,
and a test in `goat2-host-gateway` builds the names with the real function. A plain `gmail.*` tool is a server the person
set up in the engine. It is not GOAT's connector and is never purged.

Checks on 2026-12-23, Linux, synthetic data:

| Check | Result |
|---|---|
| `cargo test -p goat2-thread-store` | 500 passed |
| `cargo test -p goat2-contracts --lib` | 236 passed |
| `cargo test -p goat2-engine-opencode --lib project` | 18 passed |
| `cargo test -p goat2-engine-sdk --lib muse` | 61 passed. Needs `cargo build -p goat2-engine-sdk --bins` first |
| Clippy with `-D warnings`: contracts and thread-store (all targets), engine-sdk and engine-opencode (lib) | Clean |
| `cargo check -p goat2-host-core` | Clean |
| `pnpm check:ratchets`, `pnpm check:parity` | Clean |

The purge test cuts the work short after every single file replacement, reopens the store, checks that the thread reads
and that no message of the person is missing, then finishes the purge. Before a purge the canary is asserted to be in the
log segments, blob pack, torn tail, `card.json` and card index, so the search that finds none afterwards is known to work.

- NOT RUN: tests of `goat2-host-core` for the actor change, which has only been compiled so far.
- Clippy with three jobs was killed for lack of memory on this machine (15 GB). One job works.

### Work item 2, first part: the access ledger

Done: `GoogleAccessLedger` in `goat2-host-connectors` keeps one durable entry per connector and thread, with the log's last line
at the first request. The gateway writes it for `tools/call`, `resources/read` and `prompts/get` right before the request leaves,
and the approved draft path does the same. When the entry cannot be written, the request is not sent. Requests that policy
refuses leave no entry.

Two choices differ from Revision 3 or widen the range:

- The entry has no session generation. The line number alone sets the start, and the actor already drops items of an older
  generation.
- A request that the connector rejects after it was sent (for example 401) still leaves an entry, so the thread counts as affected.

| Check on 2026-12-23 | Result |
|---|---|
| `cargo test -p goat2-host-connectors` | 40 passed |
| `cargo test -p goat2-host-mcp --lib oauth` | 77 passed |
| Clippy with `-D warnings` for both crates, all targets | Clean |
| `cargo check -p goat2-host-core` | Clean |

Open in work item 2: the ledger signal to the actor (B4), the affected set across threads, the journal, the purge fence and
the terminal UI mark (B6).

## Phase record

| Phase | State |
|---|---|
| Plan | Written 2026-12-23. The `cxc` command is not installed here, so this file is the record |
| Audit | Round 1 (Opus 5.6, high): FAIL with 2 P0 and 10 P1. Revision 2 answered each. Round 2: FAIL with 6 blocking items, all fixes adopted in Revision 3 |
| Build | Work item 1 done, item 2 started, items 3 and 4 open |
| Check, Review | Not started |

# Codex import, thread project reassignment and thread links (#7315)

## Goal
A person moving from the Codex desktop app brings their Codex projects and conversations into GOAT 2, files any
conversation under a project (or none) afterwards, and points one conversation at another by link. Codex's own folder is
never changed by an import.

## Baseline
- Branch `goat2_feat_7315_codex_import` from `goat2` `75b6ec7461bc`.
- Class C4: new wire frames and event field, persisted threads, a read of a folder outside every workspace.

## Audit evidence
- **Import precedent:** the GOAT 1 importer (#5518): `crates/goat2-host-store/src/goat1_import/` (staging store, then
  `restore_from_staged_dir`, so a thread appears whole or not at all), `crates/goat2-host-projects/src/projects/goat1.rs`
  (folder to project), `crates/goat2-host-ports/src/core/goat1_import.rs` and one arm in goat2-host-core.
- **Resume:** `ThreadCreated.engineRef` already seeds a resumable session (native forks use it).
- **`list_acp_sessions`** lists sessions of ACP agents only and reads no history, so it cannot serve this.
- **Codex 0.180.0, synthetic `CODEX_HOME`, no model turn:** `thread/resume` of an active session works by id. An
  archived one is refused (`-32600 ... is archived`) for resume and fork, by id and by path. `thread/unarchive` moves
  the original file. Codex itself appends to a session's file when it resumes it.
- **Format (shapes and counts only, one real home):** 22,681 session files, 46 GB, largest 317 MB. The first line
  (`session_meta`) is 21 KB at the median and 55 KB at most, and reading all of them took 12 s. 15,676 are subagent
  sessions, 846 `exec`. 64 ids appear in more than one file. History is in `event_msg/item_completed` items, and older
  files use `user_message`/`agent_message`. `response_item` user messages also hold injected context.
- **Desktop state:** `.codex-global-state.json` has `thread-project-assignments`, `local-projects` (`rootPaths`),
  `projectless-thread-ids`. `session_index.jsonl` has thread names, the last row winning.
- **Links:** `goat-thread://v1/<id>` already copies, pastes as a chip with a context record, renders and opens.
  `codex://threads/<id>` is known nowhere.

## Design

### 1. Import
**Identity.** The GOAT thread id is `codex-<codex session uuid>`, lower case. The id is the deduplication key, so a second
run skips what is there, and it lets a `codex://` link resolve with no lookup table, also after the engine session changes.
A deleted import needs care, because a delete keeps the id fenced until the host restarts. An id with a live delete
receipt is listed as recently deleted and is not imported, so a restore stays possible. Any other id that is used again
gets its cell fence cleared after the install.

**Read only.** Files are opened with read access only. No SQLite file is opened, because even a read-only open of a WAL
database can create or lock side files. Symlinks are not followed. No path outside the Codex home is read.

**Which conversations.** Codex's own interactive sessions: `source` `cli` or `vscode` and an `originator` starting with
`codex` (any case). Subagents, `exec` runs, sessions other apps drove, and sessions a GOAT thread already holds as its
`engineRef` are left out and counted. Of two files with one id, the active one wins, then the newest.

**Project of a conversation**, first match: listed projectless, none. Assigned to a local project, its first root path.
The longest saved root holding its cwd. The cwd itself, unless it is the home folder, inside the Codex home, or gone.
Projects are matched or created by the existing `Goat1Projects` implementation of `Projects`.

**Two frames.** Both take `machine?` and are forwarded to the computer that holds the Codex folder, under a new peer
capability `ui_remote_settings.codex_import/1` and with ManageThreads checked there. Phones keep the existing rule for
frames that are not forwarded for them.
- `list_codex_threads {reqId, archived?, before?, machine?}` answers `codexCatalog`: a page of at most 2,000 not yet
  imported conversations, newest first (id, title cut to 200 characters, project key, archived, updatedAt, size), the
  projects, the left-out counts, the recently deleted ones and `next`. `before` is that cursor (updatedAt and id), and
  `archived` filters, so every conversation can be reached without importing the newer ones first. A page is about 2 MB
  against the 8 MB frame limit.
- `import_codex_threads {reqId, clientRequestId, threadIds: 1..=50, machine?}` answers `codexImport`: counts and
  per-thread problems without paths or text. The first id is always handled. After each file the batch stops once it has
  read 256 MB and names the ids it did not reach, which the client sends next. Failed, in use, unknown and recently
  deleted ids count as handled. The client stops when an answer handles none. Delete receipts are checked here too.

Both run in `spawn_blocking`. The default client timeout is 15 s and the default peer call timeout is 30 s, so each frame
sets both: list 60 s, import 180 s, with the peer deadline a little below the client's, as rewinds do in
`ui_control.rs`. A retry uses the same request key. Heads are read with a 1 MB line bound and cached in memory by path,
size and mtime. A body is streamed line by line with bounds per line (8 MB) and per file (512 MB). A malformed line is
skipped and counted. A bad file fails only its own thread. A file whose size or mtime changed while it was read, or whose
last turn is unfinished and was written in the last ten minutes, is reported as in use and is not imported, so a partial
history never takes the id.

**History.** One run per Codex turn. User and assistant messages, reasoning summaries, commands with output, file
changes, web searches and MCP calls become the matching `TurnItemBody`. Injected context is not shown as the person's
words. A file uses its `item_completed` items, or the older message events when it has none. Original times are kept.

**Engine.** An import always uses a Codex provider instance whose shared home is the folder that was read, and the
session's own model when that instance offers it, else its default. With no such instance the
thread takes the host's default provider and model, without an `engineRef` and with a carryover, because a Codex session
id means nothing to another provider.

**Continuing.** An active session gets `engineRef {codex, id}`, so the next message is a native `thread/resume`. From then
on Codex appends to that session, as its own app would. An archived session is imported archived, without an `engineRef`
and with a `branch.switched` context carryover whose head is the last imported run: the next message starts a new Codex
session with the imported conversation, up to the existing 64,000 byte carryover limit, and the archived original is not
touched. A session with no turns gets no such event. If the person archives or deletes an active session in Codex after the
import, the send fails with a message that says so and says to unarchive it in Codex. An older unfinished turn is closed as
interrupted. Turns made later in Codex do not appear in GOAT, and the guide says so.

**Code.** Reader and converter in `crates/goat2-host-projects/src/codex_import/` (`mod.rs`, `home.rs`, `rollout.rs`,
`convert.rs`). The staging store in goat2-host-store becomes shared by both importers. Glue in
`crates/goat2-host-ports/src/core/codex_import.rs`. goat2-host-core gets two short arms.

### 2. Project reassignment
- **Event:** `ThreadChanged.projectId`: absent keeps, null removes, a value sets. The fold and index follow. Older builds
  ignore the field, as they did for `organizedParentThreadId`.
- **Frame:** `set_thread_project {reqId, clientRequestId, threadId, projectId: string | null, machine?}`, forwarded to
  another machine as `set_thread_parent` is.
- **Service method:** `Host::set_thread_project`, used by the frame, the MCP tool and the peer path. The threads to move
  are the main thread and its side chats. Each append is its own write, so the order matters:
  1. Take `WorkspaceChangeGuard` for every thread and stop every idle session (`stop_idle_session_for_workspace`), then
     check every thread. No fence is held, and a refusal up to here has written nothing.
  2. One thread at a time, side chats first and the main thread last: take its fence, refuse when `rt.fenced` is set,
     and inside `Projects::while_live` let `append_decided` check again (`card_is_busy`, workspace, archive state, the
     caller's runtime ceiling, and `applied_seq` against the last run that was read). Release the fence. Two fences are
     never held together. A changed `applied_seq` is read again once before it refuses.
  3. List the side chats again after the main thread and move one that was created meanwhile.
  A refusal after the first write answers `partly_moved` and says to try again. Repeating the same target moves the ones
  that are still elsewhere, also when the main thread is already there. An MCP call never waits on a target's actor while
  it holds that actor's fence. `partly_moved` is a passing refusal: it is never stored under the request key, for the
  frame, the MCP call or the peer path, so a retry with the same key does the rest.
- **Project delete:** `Projects::delete` collects thread ids first and deletes them later. The delete of each thread now
  takes that thread's `WorkspaceChangeGuard`, which a move holds from its first check to its last write, and then checks
  that the thread still belongs to the project. One that moved out is skipped before anything stops. A thread that is
  being moved refuses the delete, which can be repeated.
- **Folder:** a project gives the thread its workspace root as a local workspace. No project gives the default folder for
  threads without one, so the sidebar does not file it under the old folder again. When the canonical folder does not
  change, only `projectId` is written and the session stays.
- **Conversation:** Codex takes the folder as a resume parameter and keeps its session. Other engines may key sessions by
  folder, so on a real folder change their `engineRef` is replaced by a context carryover in the same append. That event
  also clears the thread's goal and context usage. A thread with an engine session and no run yet (an unsent native fork)
  is refused, because its history would be lost.
- **Side chats** move with their main thread and cannot be moved alone. A busy one refuses the move before any write.
  Archived side chats (closing a side chat tab archives it) move along and stay archived. The archived refusal is for the
  main thread only.
- **Refused before the first write:** `thread_running` for an active or queued run, open question or resend, live subagent, or
  another workspace change. `not_allowed` for a worktree thread (its checkout belongs to the old project), a bot, subagent
  or archived thread, and an archived project. `project_not_found`, and `not_available` when the folder is gone.
- **Older machines:** the frame has its own peer capability and `requires_manage_threads`, and the organize action joins the
  `moving` match, so an older GOAT 2 answers `remote_outdated` and changes nothing.
- **MCP:** `thread.organize` action `set_project` with `projectId` (null removes), under the existing target, ceiling,
  plan mode and outside client checks. A caller cannot move itself during its own run.
- **UI:** "Move to project..." in the Move submenu of the row menu and the thread header menu opens a lazy picker with the
  machine's projects and "No project". Bots, workers, side chats and archived threads do not offer it. For a running
  thread or one in a worktree the picker opens and says why it cannot move. "Import from Codex" is a lazy dialog opened
  from Settings > Projects & Git, for the machine chosen there.

### 3. Links
- One parser per client core (`packages/shared`, `packages/goat2-client` paste, `goat2-client-core`,
  `goat2-client-markdown`) turns `codex://threads/<uuid>` into thread id `codex-<uuid>`. Only a UUID is accepted.
- Paste makes the normal thread chip when that thread exists here, so the agent gets the existing thread context
  record. A link to a session GOAT itself started has no `codex-` thread, so the client then takes the one loaded thread
  whose `engineRef` holds that id, and none when two do. Otherwise the text stays as written.
- In a message the link opens the thread. When there is none the link stays plain text.
- `thread.read` and the other thread tools take a link as `threadId`. The parse is purely lexical and runs once at
  decode, before authorization and keyed replay, so it says nothing about whether a thread exists.
  Tools have no `engineRef` fallback: a link to a thread that was not imported answers `thread_not_found`.
  `goat-thread://v1/goat2-remote:<node>:<id>` splits into `host` and `threadId`, and a different `host` is refused.
- Copy: "Copy thread link" exists. The header menu gets it too when it is missing there.

## Surfaces
| Surface | Change |
|---|---|
| Contracts | 3 frames, 2 values, 1 event field, 1 organize action. `client_frame_impl.rs`, closed frame lists, `codegen.rs`, `codegen/{schemas,typescript,fixtures}.rs`, `tests/roundtrip.rs`, generated schemas, `fixtures.gen.ts`, `remoteThreadOps.ts` |
| Organize action | Raw struct and every match in `mcp_ops/organize.rs`, `goat2-host-mcp-catalog/src/registry.json`, `agentSurface/entries/thread.ts`, `peer_send.rs`, `remote_read.rs` |
| Host | Store fold, importer, service method, arms, `commands.rs`, `command_lock.rs`, `phone_policy.rs`, `goat2-host-peer` (`peer.rs`, `thread_commands.rs`, `remote_settings.rs`, `client/handshake.rs`, `rpc/validation.rs`), `peer_entry.rs`, `RemoteMachineSurface` in `ui_panel.rs`, `goat2-host-control-runtime/src/control/remote_settings.rs`, `projects/frames.rs` |
| Client core (Rust) | `contract_verify/tables.rs`, `rpc/remote_gates_tables.rs`, `rpc/tests_envelope.rs`, link parser, minted id shape `codex-<uuid>` |
| Links | `threadLinks.ts`, `threadLinkPaste.ts`, `markdownPipeline.ts` allow list, `markdown_ffi/security.rs`, `goat2-client-markdown` |
| Web, desktop | Lazy import dialog (Settings and the projects view, with a machine choice), lazy project picker, links, en and ko strings, fake host |
| iOS, Android | Links only, through the shared Markdown parser. The follow-up with the import and move screens also adds the three frames to the fallback tables for builds without the Rust core (`MobileWireRoutingBridge.swift`, `MobileWireFfi.kt`), which already lack `delete_finished_threads` |
| Parity and docs | `surface-parity.json`, `client-parity-pairs.json` with a shared link vector, `docs/user-guides/moving-from-codex.md` |

## Tests
- Synthetic Codex home: active, archived, projectless, malformed, duplicate, subagent, oversized line, 600 sessions.
  SHA-256, size and mtime of every file and the folder listing are equal before and after list, import and re-import.
- Continue: active resumes by the Codex id, archived starts fresh with the history, archived with no turns, archived in
  Codex after the import, no Codex instance (fake Codex).
- Reuse of an id: delete then list, delete then import after the receipt is gone, run a cell, delete again.
- A session written during the import, and one with an unfinished last turn.
- Reassignment: none to A, A to B, B to none, restart keeps it, each refusal leaves the log unchanged, a move racing a
  start, a send followed by Stop during a move, a project delete during a move from it and to it, side chats (busy before, busy
  halfway then repeated, created meanwhile), same folder keeps a Claude
  session, a real folder change carries the history, a long moved thread, MCP, peer and older peer paths.
- Links: both schemes, non-UUID refused, not imported, thread the caller may not read.
- Web: dialog, picker, disabled reasons, paste chip, entry bundle within its cap.

## Limits kept
No cap raised in `scripts/ratchets.json` or the bundle budgets. No new effect hook, no new file over 1,000 lines, no new
production unwrap. Korean strings use 기기, 새 대화 and 모바일 기기.

## A-check
**Round 1** (independent, code reading only): FAIL, 0 P0, 3 P1, 12 P2, 2 P3. All 17 were accepted and are folded in above.
The P1s were the lock order of a move (possible deadlock, and a refusal after the write), delete followed by a second
import of the same id, and import frames that worked only on the local machine. Answer to the first open question: a
carryover is valid on a thread that never branched when its head is the last run.

**Round 2** (same reviewer): FAIL, 0 P0, 1 P1, 3 P2, 3 P3. All accepted and folded in: the write order for a move with
side chats and its partial outcome (P1), a project delete racing a move out of it, the 30 s peer deadline, a cursor past
2,000 rows, the batch stop rule, the limits of the `engineRef` fallback, and the missing forwarding files.

**Round 3** (same reviewer): PASS, 0 P0, 0 P1, 3 P2. The three are folded in: archived side chats move along, a project
delete checks before it stops a run, and `partly_moved` is never replayed from the request key.

## Build notes
- Two changes from the audited text, both above: the project delete uses the workspace reservation in place of a check in
  the actor, and the menu explains a refused move in the picker in place of a disabled item.
- The native Markdown parser turns a `codex://threads/<uuid>` link into the imported thread's id. The native apps have no
  `engineRef` fallback and no paste chip for it yet. That belongs to the mobile follow-up with the import and move screens.
- Builds moved to a Linux lane machine on 2026-12-25 because the development Mac ran out of disk space.

- After `goat2` grew on 2026-12-25, `goat2-host-core` would have passed its line cap. The queue calls moved unchanged to
  `goat2-host-ports/src/core/queue_ops.rs` behind a small trait, and the refusals of a project move moved next to its rules. No cap was raised.

## Code review
**Round 1** (independent, code reading only, `df36f35107`): FAIL, 0 P0, 1 P1, 3 P2, 5 P3. All nine were accepted.
- P1: a fork whose session ends with its folder would lose the history it started with. The move is refused before anything is
  written. Adding the source thread's history to the carryover would change rewinds too, so it is left for later.
- P2: turns taken back in Codex stay out of the import, a folder on a drive that does not answer counts as missing, and the
  scripts and details of a moved thread follow its real folder.
- P3: the import applies the list's filters, reads receipts after it has the import lock, the dialog sends a repeated move and
  says what a new session means, and the mobile row above is corrected.

**Round 2** (same reviewer, `ff25a5128c`): PASS, 0 P0, 0 P1, 1 P2, 3 P3. Fixed after it: a turn taken back no longer takes the
turn before it along (P2), a drive that does not answer is given up after two folders, and the Web fallbacks use the thread's
project folder, so a worktree keeps its scripts. The guide names the limit for messages added to a running turn.

**Round 3** (same reviewer, `cd3e492980`, the changes since round 2): FAIL, 0 P0, 1 P1, 1 P3. Both fixed.
- P1: the rule that gave up on a drive after two folders treated the whole home folder as one drive, so one dead mount could file
  healthy conversations without a project and in the wrong folder. The rule is gone. A folder that does not answer is told apart
  from a missing one, its conversation is left out with the reason `folder_not_responding`, and 60 s of waiting ends a batch.
- P3: turns with only raw messages count when turns are taken back.

**Round 4** (same reviewer, `11bb8af403`, the fix for round 3): PASS, 0 P0, 0 P1, 2 P2, 2 P3. Fixed after it: a share that fails
with an error counts as not answering, a drive that drops out in a batch files nothing without its project, every wait for a folder
counts, and a shell command run in Codex is no turn. One limit stays: a drive that stops between the bounded check and the project
lookup right after it can still hold that import until the drive answers.

Codex's rollback event was taken from its public source. No session file on the development Mac has one.

## Verification proofs

### Live host, synthetic Codex home
A debug `goat2-host` built from `bc6e5b5935` ran on its own home, data folder, port and token, against 705 generated
sessions (active, archived, no project, one damaged line, one running turn, one subagent, one `exec`). 15 of 15 checks passed.
A later run at the commit that adds this line passed 17 of 17, with the permanent delete below.

- The catalog listed 703 conversations in 414 ms.
- 702 imported in 15 batches in 36 s. The slowest other command sent meanwhile took 2 ms.
- The running session was refused as in use, and a second import added nothing.
- A conversation without a project moved into a project and out again. An unknown project and an archived thread were refused.
- A deleted import that can still be restored was not overwritten. Imported threads were present after a host restart.
- With recovery receipts off, a deleted import was imported again and deleted again, twice, without a restart.
- All 711 entries of the Codex home kept their path, size, modification time and SHA-256.

NOT RUN: a follow-up turn against a real Codex account from an imported thread.

### Final suites on macOS
- The 16 touched crates, at `6b43589b95`: 7,893 passed, 10 failed. Seven are the `stdio_pool` tests below. Two passed 5 of 5
  alone. `last_settled` is unreliable on `goat2` too: 19 of 200 runs failed there and 16 of 200 here.
- After the last merge of the Rust lane, seven of those crates again: 3,253 passed, and only the `stdio_pool` tests failed.
- `goat2-host` integration: import, project moves with their races, agents, linked and older machines all passed.
- Web unit: all but 11 tests in `AccountMeshJoinPanel.recovery.test.tsx`, a file this change does not touch. It passes alone.
  Its first test loads for 2.7 s of a 5 s limit, so a full run on a busy Mac times out and the next ten follow.
- Entry bundle, threads with a terminal drawer: 2,951,528 B of 2,960,000 B. No cap was changed.
- Links, over the real MCP endpoint: both link forms read what the thread id reads. A caller without the history capability gets
  the same refusal for a link as for the id, whether or not the thread exists.
- Web browser suite with the installed Chrome: 1,654 passed, 7 failed. Five fail the same way on `goat2` (`1636d966ec`) with that
  Chrome, and two passed when run again.

NOT RUN: the full Playwright suite on the final commit, native iOS and Android builds, Windows, the packaged
desktop app, and a real linked machine.

### Known failures on goat2, not from this change
Seven `stdio_pool` tests in `goat2-host-mcp` fail on macOS. Their mock server uses a GNU-only `sed` pattern, so it answers
without a request id. The files are the same as on `goat2`.

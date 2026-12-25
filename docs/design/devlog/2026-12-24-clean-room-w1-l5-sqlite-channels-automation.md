# Clean-room hardening W1-L5: SQLite journals, channels, automations and fenced Stop

Class C3. Base `e7168acd8a` (`goat2`). Branch `goat/b5aae245`.

The `cxc` command is not installed on this host. The phases (Plan, Audit, Build, Check, Done) are recorded here and not in
its persisted state.

## Goal

1. Stores on a folder shared with a virtual machine or a container never use a write-ahead log, which can corrupt there.
2. Telegram albums arrive as one turn, private Telegram chats show the answer while it is written, channel files are
   opened without following links, and automation conditions are safer to test, pause and delete.
3. A late Stop for an older run never cancels a newer one.

## Plan

### 1. SQLite journal choice (P0-06)

`crates/goat2-host-kit/src/sqlite_journal/shared_fs.rs` uses only `std` (and `libc` on macOS). It answers which shared file
system holds a path.

- Linux: the longest matching mount point in `/proc/self/mountinfo`. The later of two equal mounts wins. Octal escapes are decoded.
- macOS: `statfs`. Other systems: none.
- Types: `fakeowner`, `grpcfuse`, `osxfs`, `virtiofs`, `9p`, with or without the `fuse.` prefix.
- An unreadable mount table means "not shared", as today.

`crates/goat2-host-kit/src/sqlite_journal.rs` has `configure(conn, store, wal_sync)`.

| Folder | Journal | synchronous |
|---|---|---|
| Local | WAL | the store's present value |
| Shared | DELETE | FULL, with one structured warning per store path (`store`, `filesystem`, `journalMode`, `synchronous`) |

- It returns the mode SQLite answered. On a shared folder any answer except `delete` is an error: the store must not go on in WAL.
- The path comes from `Connection::path`. In-memory databases are left alone.
- Every call stays after the `auto_vacuum` setup, which must precede the first page.
- The strict checks in `secret_intake/burn.rs` and `usage_ledger/ledger_db.rs` compare with the chosen mode.
- A `test-support` feature registers a folder as shared, by path, so stores opened on any thread see it.

`goat2-client-cache` is a layer 0 crate that ships in the phone apps. It compiles the same `shared_fs.rs` through `#[path]` and
gets no dependency on `goat2-host-kit`. Its reader connections accept `delete` only on a shared folder.

Stores: scheduled tasks, Slack, Telegram, Discord, sidecar ledger, proactive, gateway, bot notes, usage ledger, offline
trust, secret burn, external mailbox, screen journal, client cache.

### 2. Fenced Stop

- `StopThread.expectedRunId`: optional, absent only. Clients that omit it behave as today.
- `Host::stop_thread` takes the fence. With a fence it stops a start in flight only when that start is the named run, and never
  arms a stop for a start that has not registered yet.
- `Msg::Stop` carries the fence. The actor compares it before it touches anything: screen control, queue hold, watches,
  background processes and the goal.
- Another active run answers `conflict` / `stale_run`. No active run answers ok without a `runId`. Neither changes anything.
- `stop_inner_fenced_body` today stops screen control before it compares the fence. The comparison moves first.
- An older linked machine would ignore the field and stop whatever runs. The sender therefore needs a new peer capability
  and answers `remote_outdated` without it.
- The web sends the active run id it shows with Stop.

### 3. Automations

- **Redaction before the cut.** `gate_script.rs` reads 16 KiB plus an 8 KiB overlap, redacts, then cuts. When the overlap was cut
  too, its length is dropped from the end, so a secret that starts near either cut never shows a part.
- **`test_gate_script`** `{scheduledTaskId, gateScript?, gateTimeoutMs?}` runs the stored or edited script in the routine's own folder and
  runtime mode through the same function as a real firing. It records no firing, starts no thread and uses no model.
  Answer: outcome `proceed`, `skip` or `failed`, the redacted output or reason, and the duration. The phone socket refuses it, as it
  refuses gate edits. The routine's gate editor gets a Test button.
- **`pause_thread_automations`** `{threadId}` turns off every enabled routine bound to the thread in one store transaction and answers
  their ids. The thread's automation panel gets one button.
- **Deletion guard.** An agent cannot delete an enabled routine that has a `gateScript`, or remove its gate, until the routine is
  paused. The refusal says so. People keep the present delete with its confirmation.
- **`settingsDeepLink`**: an optional in-app settings path on `FleetAlert` and `ProactiveItemWatch`, filled by the host. The web opens it
  only when it is one of its own settings routes.

### 4. Channels

- **Albums.** `media_group_id` is parsed. `AlbumCoalescer` is pure: 750 ms after the last part, 2.5 s after the first, or 10 parts.
  The polling loop holds the offset at the first part and asks again from there, so a crash loses nothing. Other updates of the
  window are handled at once and skipped when they come again. The turn has the first part's ids, all captions and all files, and
  the dedup keys of every part are recorded together.
- **Drafts.** In private chats the answer text goes out through `sendMessageDraft` at most once a second, in both connection modes. The
  outbox still sends the answer. A refusal ends drafts for the turn. `GOAT2_CHANNEL_LIVE_PROGRESS=off` turns them off.
- **`agent_session_stopped`** is already connected for both modes. Verified by its present tests, no change.
- **Files.** Staged channel files are created and read with `O_NOFOLLOW`, must be regular files, and the staging folder may not be a link.

### Limits

- `goat2-host-core/src` must not grow. `scripts/ratchets.json` does not change.
- Each behavior gets a regression test that fails on the base first.

## Audit

Round 1 (independent, Opus 5.6 at high, read only): no P0, eight P1. The report reached this thread cut off inside finding 14, so the
rest of 14, finding 15 and the verdict line are unknown. This section replaces the plan above where they differ.

| # | Finding | Change |
|---|---|---|
| 1 | The `auto_vacuum` setup reads and may rewrite an old file through its WAL before the switch | Two calls. `prepare` runs right after the busy timeout and, on a shared folder, leaves WAL with `sqlite_space::exit_wal_for_rollback`. `apply` runs after the `auto_vacuum` setup and sets WAL only on a local folder. `goat2-host-kit` depends on the layer 0 `goat2-thread-store` for it |
| 2 | More WAL stores exist | Also covered: MCP keys, artifacts, search, site notes. Known gaps, because layer 0 crates own them: thread index, limit auto resume, remote card cache, `goat2-memory` (three files) and the client cache's sibling store |
| 3 | The follow-up after a stopped start needs its own rule | The fence on `Msg::Stop` says whether the start was already stopped. Then only another active run makes it do nothing |
| 4 | A fenced Stop that is never armed waits behind the start | It is armed with its run id, and only that run takes it |
| 5 | Linked machines refuse unknown fields | The field joins the owner's allowlist behind a new capability. For a machine without it the sender drops the field, so Stop keeps working there without the fence |
| 6 | The album window would poll without a pause and reorder one chat | 250 ms between polls. Later updates of the same chat and topic wait behind the album. Other chats pass |
| 7 | A crash after delivery can lose a late file | The request id is made from the exact set of parts. A crash can then deliver an album twice and never drops a file |
| 8 | A gate test would hold the command lock | It runs off the lock, one at a time per routine |
| 9 | Drafts need the checks of Slack streaming | Same three checks: silent markers, echoed prompt, output still allowed |
| 10 | Drafts can use up the shared bot's limit | Drafts use the edit interval of the connection's cadence. A 429 ends them |
| 11 | The one-click bridge does not forward `media_group_id` | Albums are grouped for personal bots only. One-click needs a bridge change and deploy |
| 12 | The overlap must cover the longest registered secret | `max(8 KiB, max_live_secret_len())` |
| 13 | The guard must cover every agent path under the store lock | One rule in `goat2-host-ports`, used inside the `check` closures of the local delete, the peer delete and both gate edits. Pausing takes the webhook write guard and syncs the endpoints |
| 14 | `secret_intake/burn.rs` sets aside `-wal` and `-shm` but not `-journal` | `-journal` too |

Round 2 (same reviewer setup): go with fixes, no P0, two P1. Both are in the build.

| # | Finding | Change |
|---|---|---|
| 1 | Leaving WAL on every open writes the first page of a new file too early and locks out other openers | `prepare` asks for the mode under the exclusive lock and leaves WAL only when the file is in it |
| 2 | An album's first id alone hides a part that came after a crash | Parts an earlier delivery recorded are left out, the rest is a turn of its own, and all ids are recorded in one transaction |

## Build

Where the result differs from the plan above.

- **Stop.** A Stop for a named run does its full work when that run is active, or when the thread is idle. It answers `stale_run` and
  changes nothing while another run is active, while newer input waits for a slot, starts its engine or prepares its folder, and once
  another run registered after the Stop was sent. A Stop that arrives while the thread is idle still holds the queue, as it does today.
- **Albums.** An album is named by its first update id and the distance of the others from it. Confirming updates to Telegram stops at the
  first held one.
- **Drafts.** Only a linked person in a private chat gets them, as with the plan's step text. The text is the first message-sized part of
  the answer. A new assistant message has a new draft.
- **Uploads from an agent.** The Slack upload checks and reads the file a link leads to. Before, it checked only the link's own name.
- **Deep links.** The rule link is `/settings/bots-channels#proactive-briefings`, where the rules are edited. The briefing card opens
  it and refuses anything that is not a settings page. Fleet's alert button already opens the named machine's settings page and stays.
- **Static guard.** `sqlite-wal-missing-pragmas` looked only for a literal WAL pragma, so stores that moved to the helper would have left
  its view. It now counts a call of `Journal::apply` as an open site. Its allowlist is unchanged.
- **Gate test in the web.** The command waits as long as the script may run, plus ten seconds.

### Known limits

- Albums are grouped for personal bots only. The one-click bridge does not forward `media_group_id`.
- A Stop to a linked machine without the new capability goes out without the fence, so a late one can still stop a newer run there.
- On a shared folder these stores still use WAL: thread index, limit auto resume, remote card cache, `goat2-memory` (three files) and the
  client cache's sibling store.
- The native phone apps do not send `expectedRunId` yet. The host accepts their Stop as before.

## Review

Round 1 (independent, Opus 5.6 at high, read only, commit `0b97ae0efb`): go with fixes, no P0, three P1, one P2. All four were checked against
the code, hold, and are fixed.

| # | Finding | Change |
|---|---|---|
| P1-1 | The fence knew only a running run. A late Stop withdrew newer input that waited for a slot or its engine | Those phases answer `stale_run`. So does a folder in preparation, which the review did not name |
| P1-2 | A late Stop sent before a newer start registers waited behind it with the global command lock | The registration of another run answers it at once, and its message then does nothing |
| P1-3 | The client cache kept its log on disk in a shared folder, which brought the file back into WAL for readers | The log is kept on disk only where WAL is used. The test's old file now has the old settings |
| P2 | A refused draft made the answer wait through the shared limiter | Drafts are left out of it, as typing is |

Round 2 (same reviewer, commit `454c6ac7dd`): go, no P0, no P1. All four are closed. Two P2 stay open for a follow-up.

- A late Stop still holds newer input in the queue while a workspace is restored or a collect window is open, as on an idle thread.
- When an agent's Stop reached a start first, a person's Stop of the same run can lose its queue hold in a very narrow order of events.

To keep `goat2-host-core/src` from growing, the capability refusals in `ui_control.rs` became one table. The messages are the same. A later
merge replaced the table, see below.

## Verification

Before the merges with `goat2`, on `7a7cc4acb6`. `CARGO_BUILD_JOBS=2`, `--test-threads=2`.

| Check | Result |
|---|---|
| `goat2-host-kit`, `goat2-host-channels`, all lib tests | 447 and 502 pass |
| `goat2-host-scheduler`, all lib tests | 161 pass |
| Client cache, client core, contracts, peer, all lib tests | 62, 751, 261 and 93 pass |
| `goat2-host-core`, selected (stop, schedules, remote control, dedupe) | 153 pass |
| `goat2-host-mcp-dispatch`, selected (starts, stops, schedules) | 70 pass |
| `goat2-host-ports`, selected (routines, command lock, keys) | 146 pass |
| `goat2-host-ws`, selected (phone) | 147 pass |
| Nine store crates, selected (shared folder, ledgers, journals, proactive) | 349 pass |
| Contract integration tests that touch the changed types | 490 pass in 81 files |
| Clippy, 22 changed crates, `--all-targets -D warnings` | clean |
| `cargo fmt --all --check`, `check-layers.py --manifests` | clean |
| `check:ratchets`, `check:parity`, `check:i18n`, frontend layers, regex, discipline | pass, no cap or allowlist changed |
| Web and `contracts-rs` typecheck | clean |
| Web unit tests of the changed areas | 629 pass |
| Web browser tests of the changed cards, with the installed Chrome | pass, checked in Light and Dark |

With the review fixes switched off, the two new Stop tests and the client cache test fail.
The other new tests were written with their code and were not run against the base first.

### After the merges

The branch took `goat2` in twice, at `bd6059e164` and at `a0ded6bad1`. Each time a file of this change had a conflict.

- The first merge hid the drafts without a conflict. `goat2` had moved the visible text of a streamed message behind a new step that
  removes inline mark syntax. The draft tests failed, and drafts now take that step.
- The second merge met the refusal table in `ui_control.rs`. The table now asks `ThreadCommandKind::capability` as `goat2` does.

Run again on `81d7f9b06f`: Clippy on the changed crates, all lib tests of the host kit (453), channels (507), client cache (62), contracts
(275) and peer (93), selected tests of six more host crates (495), 657 web unit tests, 19 web browser tests, the web typecheck and every gate
in the table. All pass. `goat2-client-core` passes 781 tests and fails 2.

Those two fail because of `goat2` at `a0ded6bad1`: the new frame `delete_finished_threads` is missing from the phone client's tables. This
branch does not touch it.

### Merges for PR #7335

`goat2` went on, so the branch took it in again at `abccdd52f9`, `c9e2feb783`, `039284051d` and `35f7f0c3a7`.

- `command_receipts.rs` lost its tests to a file of their own. This change's one line moved with them.
- `goat2` made the same cleanup of machine names in `ui_control.rs`. The table is gone again. The refusals of `goat2` moved word for word
  to `goat2-host-peer/src/client/outdated.rs`, beside the capabilities they ask about, which keeps `goat2-host-core/src` from growing.
- The scheduler now reads the `test_gate_script` command itself, for the same reason.
- `goat2` fixed the two `goat2-client-core` tests named above (#7337).
- The external jobs of #7302 stop whatever a job's threads do now, so their Stop names no run. Their new store
  (`goat2-host-ports/src/external_jobs/db.rs`) still uses a write-ahead log on shared folders: one more open gap.

Run on `f21927e959`, one cargo job at a time: Clippy on ten crates, the contract files, all lib tests of client core (783) and ports (683),
the web typecheck, the web unit tests and every gate. All pass. `goat2-host-mcp` passes 447 lib tests and failed 3 upload tests, because this
machine has a stray file at `/tmp/x`, a path those tests expect to be empty. With an empty `/tmp` they pass. Run one merge earlier, on
`a9ce69ce92`: all lib tests of core (733), peer (94) and scheduler (161), and 214 selected tests of `goat2-host-mcp-dispatch`. All pass.

The independent review covers the code up to `454c6ac7dd`. What came later had no second reader: the draft step, the conflict resolutions,
the move of the refusals, the shorter path of the gate test and a test helper without `expect`.

NOT RUN:

- A real shared folder. Tests mark a local folder as shared, and the mount table parser is tested on sample tables.
- macOS and Windows builds. The `statfs` lookup and the Windows open flags are not compiled here.
- The real Telegram and Slack services. Tests use fake servers.
- `goat2-host` integration tests. They compile under Clippy and were not run.
- The full workspace test suite and the full web suite, because of the 16 GB of memory on this machine.
- CI. This machine may not push.

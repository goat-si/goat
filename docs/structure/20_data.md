# 20 Data

```
<dataDir>/                     ~/.goat2-dev (Dev) | ~/.goat2 (Nightly; server installs on either channel) | ~/.goat2-release (Stable app)
  cards.sqlite                 card index (cache; rebuildable from folders)
  ui-state.json                visits, read marks, pin order (not thread history)
  host.json                    running host: pid, port, generation (+ token, 0600; read by an app that attaches)
  bots/<botId>.json            BotProfile {botId, name, purpose, face{shape,color,goat}, role main|member, sessionThreadId, defaultModelSelection}; main bot GOAT created on first start
  settings.json                host settings
  secrets/                     host-owned secrets
  skills/<folder>/SKILL.md     global skills
  worktrees/                   managed worktrees (override: worktreesDirectory)
  memory/                      memory files and index
  pen/                         this machine's Pen 2 node state
  control/                     control record (crates/goat2-control/src/disk.rs)
  search.sqlite                thread search index (cache)
  mcp-keys/                    keyed MCP outcomes (below)
  logs/stalls.ndjson           event-loop / blocking stall records
  threads/<threadId>/
    goat.jsonl                 ONLY source of truth, append-only (compaction swaps it for header + checkpoint + tail), line = {v, seq, at, ...event}
    goat.<first>-<last>.jsonl.zst  sealed older lines of a compacted goat.jsonl (zstd); goat.jsonl then starts at a checkpoint
    card.json                  {"v":1,"card":ThreadCard,"fold":Fold}, atomic replace
    blobs/<itemId>.txt         bodies > 64 KB
    blobs/<itemId>-<rand>.txt  tool output (CommandExecution/DynamicTool), redacted, <= 256 KiB, via ItemCompleted.blob (owner 2026-12-01): a command's text, a dynamic tool's JSON value
```

Format freeze: v1 of `goat.jsonl` lines and `card.json` is **frozen since `39b36a4`** (lane A's store merge). Before that, contract changes need no legacy readers. After it, persisted shapes change only
additively (new optional fields, new event types that readers skip) or bump `v` with a reader for the old one;
a frozen v1 sample log + card.json fixture guards it. `cards.sqlite` is a cache and may change freely (rebuild).

Rules (PRD storage.md): append-only log, completed items only, `run.started` written before sending to
the engine, card index writes batched only during a run (dirty mark first, write-through otherwise),
no "read every thread body" API, no log migrations (per-line `v`), index epoch new per host start.
Compaction (perf finding 9): past 64 MiB, the lines before the next checkpoint written after `run.finished`
move into a sealed segment; seqs and epoch stay the same, replay never decompresses (stale cursors get a
snapshot), `read_page` pages back into segments; see `crates/goat2-thread-store/DESIGN.md` (Compaction).

## The log events — `crates/goat2-contracts/src/log.rs`

| Event | Written when |
|---|---|
| `thread.created` | thread created |
| `thread.changed` | changed fields only (title, model, archived, ...) |
| `input.accepted` | input enters the mailbox (sender's requested mode) |
| `input.changed` | queued input edited, cancelled, reordered or promoted to steer |
| `input.delivered` | engine answered a steer or turn start for that input: accepted / declined / unknown |
| `run.started` | before sending to the engine (dispatch boundary) |
| `run.accepted` | engine acknowledged the turn |
| `item.completed` | an item finished (no deltas) |
| `request.opened` / `request.resolved` | approval / question / signin / resend |
| `run.finished` | completed / failed / interrupted / unknown (v1 run status names) |
| `child.started` / `child.reported` | parent side of a worker thread |
| `user.notified` | `send_to_user` ack / result |
| `checkpoint` | `{card, fold}` after each run |
| `provider.switched` | (G16) a started thread moves to another provider instance, written only between runs; names its handoff. The next run delivers the handoff (`TurnItemBody::Handoff` with `coveredRunOrdinals {from,to}`, redacted like every item) |
| `input.steering` | a steer's send boundary, before the host calls the engine |
| `input.steer_read` | the engine read a delivered steer |
| `goal.updated` | the session's provider goal changed (null clears it) |
| `session.cleared` | the provider session context was reset; earlier lines stay |
| `branch.switched` | the active head moved to an earlier turn or another branch; the log is not cut |
| `google_workspace.data` | before Google Workspace data of the named connectors enters the thread |
| `secret.scrubbed` | a secret was removed from earlier lines (names no value) |

Lines are `v` 1 except the kinds fenced from older builds: `provider.switched` 2, `goal.updated` 3, `session.cleared` 4,
`branch.switched` 5 (`crates/goat2-contracts/src/limits.rs`; a `checkpoint` takes the version of the state it holds).

`Fold` (contracts `log.rs`, owned by lane C, shaped with lane A; G16 adds `pendingHandoff`, card gains `handoffPending`): `{activeRunId, activeRunInputIds, activeRunReachedEngine, queuedInputs [{inputId, text, mode, source, attachments?}], heldInputs, openRequests, runningChildIds, lastRunOutcome, counters {inputs, runs, items}}` and later additive fields — enough to continue from a checkpoint without the log before it (fields beyond the first cut requested by lane A 2026-11-28).

Input text over 64 KB is refused by the store; the host turns it into an attachment (`blobs/`) first. One type for `card.json` and `checkpoint`; the store never keeps its own.

Card status precedence: needs_you (open request or unresolved unknown, kind `resend`) > running >
failed workspace preparation (`workspace.preparation` failed: its input waits for Retry; P5-W) >
queued > failed (last run) > idle.

Engines' own transcripts are pointed at, never copied: Codex by thread id + `(turnId, itemId)`.

v1 names on persisted shapes (lane C `c276326`, owner-approved R1–R8): card `latestAnswerExcerpt`, `archivedAt: string|null`,
`engine {providerInstanceId, modelSelection (v1 ModelSelection), runtimeMode, cwd}`; approval answers `accept | acceptForSession |
acceptAlways | decline | cancel`; decision option `consequence` required; `input.delivered` outcome adds `refused`.

- `<dataDir>/search.sqlite` (P5-S, 2026-11-29): thread search index. Cache only (FTS5 trigram), rebuildable from the thread folders; per-thread `indexedSeq` compared with the card's `appliedSeq`. Rebuilt in the background after the first cards frame, most recently updated threads first, paused under host pressure, resumable.

## Keyed MCP state (E2, P5-M, P5-K, 2026-11-30)

`<dataDir>/mcp-keys/` (E2 `crates/goat2-host-ports/src/mcp/keys.rs`, private permissions (Windows: folder and file pinned as handles with a verified owner-only descriptor; an existing store whose folder, database or -wal/-shm/-journal is not owner-only, or whose database is missing, fails closed for good: the key store's permissions are not owner-only, so GOAT will not open it, keyed calls are refused and the host logs each reason once (`mcp_keys` in host.jsonl). The first refusal writes an owner-only `mcp-keys.refused` marker in the data folder; while it exists the store stays refused even if its permissions read as exact again, and also when no `mcp-keys` folder is present (the reason names the marker). If the marker cannot be written, this start still refuses and the reason says the refusal could not be recorded. Every refusal caused by the store's ACL or identity checks is recorded in `mcp-keys.refused` (or reported as unrecorded); later open/init failures on a verified owner-only store (SQLite open, WAL/schema init, pin re-check, prune) and the data-folder pin / marker lookup itself are transient, are not recorded, and are retried on the next start. The marker exists for handles kept while the ACLs were not owner-only, and these failures never open a permissive store. To reset it, quit GOAT, move the `mcp-keys` folder, any `mcp-keys.untrusted-*` folder and the `mcp-keys.refused` file out of the data folder, and start GOAT again; the saved outcomes in it are not carried over. Restoring permissions is not a fix (handles another account opened while the store was permissive survive an ACL change); only a missing store is made, whole under `mcp-keys.creating-<uuid>` and then renamed into place), hourly prune) is the one host-wide keyed-outcome store. Namespaces: keyed MCP outcomes (24 h); coding MCP approval/delete state (P5-M: owner-approved `needs_human` deletes, no new data file, no new log event kind); merge-back receipts (P5-K, pending its final shape). Not thread history.

Merge-back receipts (P5-K, d915ba6, owner-approved 2026-11-30): a `merge_back` KeyDomain table inside `<dataDir>/mcp-keys/mcp-keys.sqlite` (E2's shared keyed-record store; `crates/goat2-host-ports/src/mcp/key_domains/merge_back.rs`), same private open/permission checks and the one hourly prune; data-dir-less hosts use Memory, so merge-back answers `not_available` there (Windows is durable since `goat2_win_mcp_keys`). Key = sha256("merge-back:" + clientRequestId) (raw id never stored). Row: salted canonical request digest, target thread id, target boundary {epoch (canonical UUID = incarnation), lower_seq > 0}, state reserved | admitting | accepted | rejected | unresolved, boot id + attempt id (ownership), input id when accepted, fixed reject code when rejected, timestamps; ids capped at 256 chars; no free text. Retention: accepted/rejected expire 7 days after settlement (a clientRequestId is honoured for 7 days, then it is a new request); reserved/admitting/unresolved are never pruned; prune validates each full row and rolls back on inconsistency. Not a log event and not thread history; the `InputAccepted` log line gains optional `kind` (`merge_back`), `source {threadId, runId, seq, epoch}` and `requestHash`.

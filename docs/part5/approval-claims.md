# Host approval claims (lane E design for P5-M)

Status: design only, no product code. Written by a research child of lane E for P5-M's MCP approvals
(project.delete, worktree.remove with unsaved changes, another thread's thread.delete).

Code references are at **goat2 `c69899b1c0857d21dc61b80a2573b30ce2e5001d`** unless a line says otherwise.
P5-M's branch is cited at `goat2_mcp_coding` `6dc0ef8244`; the PRD at the private clone
`goat2-design` `db37071` (prd-src/part5/mcp.md). Anything not settled by the code or a written
decision is marked **OPEN**.

## 0. What is already agreed, and what this document adds

Agreed between lane E and P5-M's architect (not reopened here):

- An approval is opened through the thread actor as `request.opened` with `runId: null`,
  `origin: agent` and `expiresAt` (the fields exist: `RequestOpened` in goat2-contracts, used by
  `request_ask`, `core/mcp_ops.rs:891-916`).
- The authority for the approval's state is a row in E2's keyed-record store
  (`mcp/keys.rs`, one SQLite file `<dataDir>/mcp-keys/mcp-keys.sqlite`, domains registered in
  `DOMAINS`, `mcp/keys.rs:57`). States: `open | approved | executing | done | cancelled | expired |
  withdrawn | unknown`.
- Every transition is one compare-and-set in one SQLite transaction that checks the row
  generation, the authority versions, the claim deadline and not-withdrawn together.
- Cancel or expiry before the claim CAS prevents the effect; after it, cancel answers `too_late`.
  The deadline is a claim deadline only.
- Per-thread authority locks are taken only through one helper that sorts and dedupes ids
  (`Arc<tokio::sync::Mutex<()>>` map; an entry is swept only at `strong_count == 1`).
- Per-target locks (project id, canonical worktree path) are held by the claim from the check
  through the end of the effect, and by every writer of that target.
- Receipts: project `{id, name, path}`; worktree `{path, branch, branchDeleted, notes}` (notes
  redacted); thread `{accepted | rejected, result}`; all bounded and redacted.

Facts found at this head that shape the rest:

1. **No approval-relevant mutation is wired yet.** `DeleteThread`, `ChangeThreadWorkspace` and
   `HandoffWorktree` exist in the contract but the host refuses them with `not_available`
   (`core/commands.rs:1356-1366`). `Projects::create/update/delete` and `while_live` have no caller
   outside `projects/` (only a read at `core/commands.rs:2195`); `ProjectThreads` has no production
   implementation (only `projects/tests.rs:91,680`). The `worktree` module is not called from
   outside itself. So every rule below is a requirement on code that P5-P, P5-W, P5-T and P5-M are
   about to wire, plus the few live paths named in section 2.
2. **`parent`, `project_id`, `kind` and `engine.cwd` never change after `thread.created`.**
   The fold's `thread.changed` arm (`goat2-thread-store/src/fold.rs:279-346`) has no field for any of
   them, and `ThreadChanged` (`goat2-contracts/src/log.rs:180-330`) has none either. Every thread is
   created with `project_id: None` (`core/commands.rs:216`).
3. **`mcp/key_domains/` does not exist at this head.** `DOMAINS` is empty (`mcp/keys.rs:57`). P5-M's
   branch adds `mcp/key_domains/operation_cancel.rs` and an operations registry
   (`goat2_mcp_coding@6dc0ef8244`, `mcp/operations.rs:85`). The approvals domain goes beside it.
4. **Awaiting your own actor while holding your own fence deadlocks.** The code already says so and
   avoids it (`core/mcp_ops.rs:743-751`). The agreed "open through the actor" therefore means: check the
   fence, drop it, then ask the actor, which re-checks the run (section 1.2).
5. `ThreadStore::card` and `ThreadStore::fold` turn a read error into `None`
   (`store/mod.rs:264-266,272-274`). An unreadable thread looks deleted. Approval code must use
   `card_checked` (`store/mod.rs:268`) and a new checked fold (section 3).
6. A thread's log is verified lazily: health starts `Unverified` and a bad log is found on first touch
   (`goat2-thread-store/src/store.rs:247-261,1796-1800`). The startup gate therefore has to touch the
   threads that live approval rows reference, and only those.

## 1. The protocol in one page

### 1.1 Data (one new KeyDomain, `mcp/key_domains/approvals.rs`)

```
approvals(
  approval_id   TEXT PRIMARY KEY,   -- digest(owner thread, path, clientRequestId) via KeyStore::digest
  owner_thread  TEXT NOT NULL, owner_epoch TEXT NOT NULL, request_id TEXT NOT NULL,
  path          TEXT NOT NULL,      -- project.delete | worktree.remove | thread.delete
  args_digest   TEXT NOT NULL,      -- KeyStore::digest(args); args never stored (keys.rs:9-12)
  target_kind   TEXT NOT NULL,      -- project | worktree | thread
  target_key    TEXT NOT NULL,      -- project id | canonical worktree path | thread id
  fingerprint   TEXT,               -- digest of the target state the person saw (section 5)
  state         TEXT NOT NULL, generation INTEGER NOT NULL, boot TEXT NOT NULL,
  expires_at    INTEGER NOT NULL,   -- claim deadline (ms)
  log_closed    INTEGER NOT NULL,   -- 1 once the owner's request.resolved is written
  receipt       TEXT,               -- bounded, redacted JSON
  retain_until  INTEGER NOT NULL)
approval_threads(approval_id, thread_id, epoch, auth_version, PRIMARY KEY(approval_id, thread_id))
approval_authority(thread_id PRIMARY KEY, epoch TEXT, auth_version INTEGER, log_seq INTEGER)
```

`approval_threads` is the snapshot of every thread whose authority the approval depends on: the
owner (caller) always, plus the target thread for `thread.delete`, plus the thread that owns the
worktree for `worktree.remove` when there is one. `approval_authority` holds the current version per
thread and the log seq of the line that last bumped it.

Memory (Host): `authority_locks` (map of per-thread tokio mutexes), `target_locks` (same shape, keyed by
`(kind, key)`), `authority_dirty: Mutex<HashSet<ThreadId>>` (a leaf std mutex), `approval_gate`
(closed until startup reconciliation ends), `claims_in_flight` (for shutdown, section 4.4).

**Newer goat2 (after this document's base).** goat2 `31322fc` ("keyed store API for domains that settle
their own MCP key") adds `KeyStore::{reserve_in, state_in, admit_in, complete_in, unknown_in,
release_in, orphan_unknown_in}` on a transaction the caller holds through `with_db`. The approvals
domain should use them so the row and the opening call's MCP key move in the same transaction:
`admit_in` with the insert at open, `complete_in` (or `unknown_in`) with `executing → done`, and
`orphan_unknown_in` with the startup step that turns `executing` into `unknown` (section 3, step 3).
`DOMAINS` is still empty and `mcp/key_domains/` still absent there; the rest of this document is
unchanged by it.

### 1.2 Transitions

| Step | Who runs it | Locks (in order) | SQLite CAS | Log line on the owner |
|---|---|---|---|---|
| open | owner's actor (MCP handler checked its fence, dropped it, asked the actor) | authority set {owner, snapshot threads} | insert `open`, gen 1, snapshot versions | `request.opened` (after the insert) |
| approve | owner's actor, from `ResolveRequest` | authority set | `open → approved` | none (the ask stays open so a person can still cancel) |
| decline / cancel | owner's actor, from `ResolveRequest` | authority set | `open` or `approved` → `cancelled`; `executing` or `done`: answer `too_late` | `request.resolved{cancel or decline}` |
| claim | claimer task (tracked, no fence, no command lock) | targets, then authority set | `approved → executing` (gen, deadline, versions, not withdrawn, boot := this boot) | `request.resolved{accept}` |
| effect | claimer task | targets held; authority set held only if the effect changes authority (delete) | none | none |
| finish | claimer task | targets held | `executing → done` + receipt (gen only) | answer input with the receipt |
| expire | approvals timer | authority set | `open` or `approved` → `expired` where `expires_at <= now` | `request.resolved{cancel, "expired"}` (by the owner's actor, fire-and-forget) |
| withdraw | agent, or any authority bump | authority set | `open` or `approved` → `withdrawn` | same, by the owner's actor |
| restart | startup gate | none (before anything runs) | `executing (other boot) → unknown` | `request.resolved{cancel, "outcome unknown"}` |

Notes:

- **Who claims.** The claim runs in a host task spawned by the owner's actor right after a successful
  approve (and by the startup gate for rows left `approved`). P5-M's MCP call (or its operation handle,
  `goat2_mcp_coding@6dc0ef8244 mcp/operations.rs`, state `waiting_human`) observes the row; it never
  claims itself. This keeps the claim off the command lock (a person's click must not run a cascade
  under `command_lock`) and off every fence. **OPEN** for P5-M: confirm, or say which task claims.
- `approved` exists for the time a claim waits for its targets, a dirty authority (section 4) or the
  startup gate. A person can still cancel in that window because the request is not resolved in the
  log until the claim CAS succeeds.
- `ResolveRequest` must read the row before `resolve` looks at the fold, so a cancel after the claim
  answers `too_late` instead of `request is not open` (`core/actor.rs:3086-3091`).
- The current `resolve` turns an agent ask's answer into a system input (`core/actor.rs:3245-3262`).
  For approvals the input is written at `finish` with the receipt (or at cancel/expire with the reason).
  **OPEN** for P5-M: the exact input text.
- A thread deleted by its own approval (a project cascade that includes the owner) cannot take the
  finish line; the row still reaches `done` and the waiting MCP call gets the receipt.

### 1.3 Authority events

An authority event is a log line that changes something an approval depends on. Every writer of one
runs the same helper:

```
mutate_authority(ids, write):
  guard = authority_locks.lock_set(ids)        // sorted, deduped, all-or-nothing
  if gate closed or any id dirty: reconcile(ids) under guard, or refuse (nothing written)
  appended = write()                           // host.append*, publish order inside
  ok = appended.is_ok() && bump(ids, seqs).is_ok()   // one SQLite tx: versions+1, log_seq,
                                                      // withdraw open/approved rows referencing ids
  if !ok: authority_dirty.extend(ids)          // BEFORE the guard drops
  drop(guard)
  notify owner actors of withdrawn rows        // fire-and-forget Msg, never awaited
```

Events at this head and planned (section 2 has the paths):

- `thread.changed` carrying `runtimeMode`, `providerInstanceId`, `archivedAt` or `workspace`.
- thread deletion (the card disappears) and thread re-creation under the same id (epoch changes;
  `thread.start` keys make stable ids, `core/mcp_ops.rs:266-271`).
- planned: a parent change (P5-T detach), a project membership change (thread move, creation in a
  project), a permission profile change.
- a fence trip on the owner (memory only; it marks the thread dirty, section 4).

Not authority events, argued in section 2: title, pin, snooze, settle, follow-up mode, model within
the same instance, run start/end, tokens and process generation, queue edits, child started/reported.

## 2. Inventory of authority inputs (requirement 2)

"Path kind" is one of: **actor** (inside a thread actor's message handler), **command** (a UI command
in `core/commands.rs`, under `command_lock` unless listed at `core/commands.rs:420-428`), **MCP**
(`core/mcp_ops.rs`, normally under the caller's fence), **startup**, **settle** (`core/settle.rs`),
**timer** (`thread_actions/timers.rs`), **store** (goat2-thread-store).

### 2.1 Caller kind (person, bot, worker, child)

| What | Read at | Mutated at | Kind | Protocol |
|---|---|---|---|---|
| person | a UI command has no `Caller`; `core/commands.rs:320 handle` | n/a | command | A person's own effect needs no approval (PRD part5/mcp.md:28: only agent calls go to approval). |
| bot / user / worker | `Runtime.kind` (`core/mod.rs:139`) read by `caller` (`core/mcp_ops.rs:211-254`) | set once at `actor::spawn` from `card.kind` (`core/actor.rs:343-346`); `card.kind` set only at creation: `create_thread` (`core/commands.rs:201-225`) via `Host::create` (`core/mod.rs:932-942`) | actor (spawn) / command / MCP | Immutable after creation, so no approval can see it change. Creation paths: `StartThread` (`core/commands.rs:744-904`, command), `thread_start` (`core/mcp_ops.rs:257-500`, MCP under caller fence), `create_bot` (`core/commands.rs:1941`, command), `load_bots` (`core/commands.rs:1990`, startup). A new id cannot be in an existing snapshot; a re-created id has a new epoch, which the claim compares. |
| child (worker with a parent) | `card.parent` in `own_child` (`core/mcp_ops.rs:128-150`); `Runtime.parent` (`core/actor.rs:345`); `Actor.parent` (`core/actor.rs:342,351`) | creation only (same paths) | — | Same as kind. See 2.2 for the planned detach. |

The caller's run (`Caller.run_id`) authorizes only the opening call. After that the approval is
thread-level (`runId: null`, agreed), so run end (`finish_run`, `core/actor.rs:2766-2850`), engine
restarts and token rotation (`issue_token` `core/mod.rs:1396`, `revoke_tokens` `core/mod.rs:1411`) are
argued unable to affect it.

### 2.2 Parent and child links

| What | Read at | Mutated at | Kind | Protocol |
|---|---|---|---|---|
| `card.parent` | `own_child` (`core/mcp_ops.rs:128`), `Runtime.parent`, store validation of `child.started` under the parent's slot (`store.rs:2482-2495`) | creation only (`core/commands.rs:858`, `core/mcp_ops.rs:412`) | command / MCP | No live mutation. |
| parent's child set | `fold.running_child_ids`, card `children` counts (`shared.counts_for`, `store.rs:2843-2849`) | `child.started` (MCP `thread_start`), `child.reported` (actor `child_result`, `core/actor.rs:2982-3033`; settle `core/settle.rs:58-104`) | MCP / actor / settle | Not an authority event: a new child cannot be in an existing snapshot, and a report changes no link. |
| **planned: detach a child** (P5-T scope, docs/lanes/PART5.md "P5-T") | — | needs a contract field: `ThreadChanged` has no `parent` (`log.rs:180-330`), the fold has no arm | — | Must run in the child's actor and use `mutate_authority({child, old parent})` (two locks, one helper call). It must also update `Runtime.parent` and `Actor.parent`, both cached at spawn (`core/actor.rs:342-346`), or `after_run` keeps reporting to the old parent (`core/actor.rs:2938-2978`). **OPEN** for lane C (field) and P5-T. |

### 2.3 Project membership and project rows

| What | Read at | Mutated at | Kind | Protocol |
|---|---|---|---|---|
| `card.project_id` | card index column (`goat2-contracts/src/card.rs` `project_id`), `Store::find` (`store.rs:2724`) | always `None` at creation (`core/commands.rs:216`); never changed (fold) | — | No live mutation. |
| **planned: thread created in a project** | — | `Projects::while_live` (`projects/service.rs:561-573`), no caller yet | — | Take `target(Project p)` first, then `while_live` (ops lock) around `Host::create`. |
| **planned: thread moved between projects** | — | no contract field | — | `target(old, new)` sorted, then `mutate_authority({thread})`. **OPEN** for lane C / P5-T. |
| project rows (`projects.json`) | `list`/`get` (`service.rs:540-559`), `get_by_workspace_root` (`:670`) | `create` (`:769`), `bootstrap` (`:801`), `update` (`:811`: title, root, archive, pin, scripts, defaults), `delete` + cascade (`:840-898`), retention sweep in `open_at` (`:414-450`) | no production caller yet; `open_at` runs in `Host::open_with_factories` (`core/mod.rs:422-430`, startup) | Every mutator takes `target(Project id)` before the ops lock. The sweep runs before the gate opens, so no claim can race it. Project rows have no version: the claim re-reads the row under the target lock and compares `updatedAt`/`deletedAt` and `workspaceRoot` with the fingerprint (section 5). |

### 2.4 Runtime / access mode

| What | Read at | Mutated at | Kind | Protocol |
|---|---|---|---|---|
| `card.engine.runtime_mode` | engine turn settings; `start_runtime_mode` for children (`core/commands.rs:234-244`) | creation; `ChangeThread` (`core/commands.rs:1052-1090`) → `change` (`core/commands.rs:1738-1745`) → `Host::append` (`core/mod.rs:902`). Fold `fold.rs:302-304` | command (not the actor) | `ChangeThread` must call `mutate_authority({thread})` when `runtime_mode` is set. |

### 2.5 Provider instance

| What | Read at | Mutated at | Kind | Protocol |
|---|---|---|---|---|
| `card.engine.provider_instance_id` | `provider_change` (`core/commands.rs:1754`) | `ChangeThread` (same path); the store refuses it once the thread has an input, a run or an engine ref (`store.rs:2259-2264`). Fold `fold.rs:293-295` | command | Argued unable to affect: opening needs an active run on the owner (`core/mcp_ops.rs:236-243`), so the store refuses any later move; a target thread's provider is not an input. Still route it through `mutate_authority` (same command, no extra cost). |
| provider instance settings | `providers/mod.rs` (state/writer locks `:163,167`) | `SetProviderInstance` (`core/commands.rs:1154`) | command | Not an input: the approval authorizes a host effect, not an engine action. |

### 2.6 Workspace (cwd, worktree)

| What | Read at | Mutated at | Kind | Protocol |
|---|---|---|---|---|
| `card.engine.cwd` | engine start, checkpoints (`core/actor.rs:2834-2839`) | creation only (`engine_config`, `core/commands.rs:248-259`; MCP `thread_start` `cwd` arg) | command / MCP | No live mutation. |
| `card.workspace` | card | fold `fold.rs:317-319`; **no writer in the host at this head** | — | Planned writers: `ChangeThreadWorkspace`, `HandoffWorktree` (contract `subscribe.rs:1349`; refused `core/commands.rs:1361-1363`), P5-W "move a running thread into a worktree", P5-K fork carry. Each: `target(old path, new path)` sorted, then `mutate_authority({thread})`. |
| worktree folders | `git worktree list` (`worktree/list.rs:77`) | `create_worktree` (`worktree/create.rs:797`), `release_worktree` (`:1253`), `remove_worktree` (`worktree/remove.rs:24`), `prune_worktrees` (`worktree/remove.rs:110`), setup script (`worktree/setup_script.rs`) | no caller yet | Target locks (section 5). |

### 2.7 Deletion

| What | Read at | Mutated at | Kind | Protocol |
|---|---|---|---|---|
| thread exists | `card`/`card_checked` | `Store::delete_thread` (`store.rs:3271-3340`) via `LaneAStore::delete` (`store/mod.rs:291-295`) and `SearchingStore::delete` (`search/wrapper.rs:139-143`). **No production caller**: `DeleteThread` refused (`core/commands.rs:1361`), `ProjectThreads` unimplemented | — | Planned P5-T delete and the project cascade use `mutate_authority({thread})`; the bump withdraws rows that reference the thread. |

### 2.8 Archive

| What | Read at | Mutated at | Kind | Protocol |
|---|---|---|---|---|
| `card.archived_at` | card | `archive_thread` (`core/commands.rs:1864-1905`, also archives side chats) → `change` → `Host::append`. Fold `fold.rs:308-310` | command | `mutate_authority({thread} ∪ side chats)`. Proposal: archiving the owner withdraws its open approvals (an archived thread's ask is out of sight). **OPEN** for P5-M/owner: confirm. |

### 2.9 Fence

| What | Read at | Mutated at | Kind | Protocol |
|---|---|---|---|---|
| `Runtime.fenced` / `Actor.fenced` | timers (`thread_actions/timers.rs:80-87,243-249`); `settle_fenced` clears the active run (`core/actor.rs:3552-3580`) | `trip_fence` (`core/actor.rs:510-513`) on any actor write failure (`core/actor.rs:434-446,488-508`) | actor | A fenced owner cannot take the claim's log lines. `trip_fence` must add the thread to `authority_dirty` (a set insert, no lock order issue). The fence is memory only; the next start reconciles. Note: a respawned actor starts with `fenced = false` (`core/actor.rs:369`) while `Runtime.fenced` stays set; the dirty set must live in `Host`, never in the actor. |

### 2.10 Planned permission profiles

None in code: "GOAT 2 has no permission profiles yet" (`goat2-contracts/src/decision.rs:6`). The PRD
keeps v1's capability names and says bot rights over other threads wait for permission profiles
(prd-src/part5/mcp.md:18,25). When they land, a per-thread profile change is an authority event; a
global profile change needs a global authority version (one row in `approval_authority` with
`thread_id = '*'`, included in every snapshot). **OPEN** for Part 7 / P5-M.

### 2.11 Other mutable state looked at and ruled out

- `thread.changed` title, pin, snooze, settle, auto-settle, follow-up mode, title source: command
  paths in `core/commands.rs:944-1051`, actor `write_on_card` (`core/actor.rs:1079-1090,3277-3290,3380-3392`),
  timers `settle_quiet`/`wake` (`thread_actions/timers.rs:75-125,237-262`). None decides who may delete
  what.
- Auto-settle stops a live session (`Msg::Settled`, `timers.rs:110`); the approval is runless, so unaffected.
- Settings `worktreesDirectory` (managed-folder check, `worktree/directory.rs:229`): read live by the
  claim under the target lock, so a change before the claim is seen.
- Bot profiles (`core/commands.rs:1925-2000`): `UpdateBot` is refused (`core/commands.rs:1356`); bot
  rights are Part 7.

## 3. Startup gate (requirement 1)

Order today: `Host::open_with_factories` opens `projects.json` (`core/mod.rs:422-430`) →
`server::start` runs `host.start` (`server.rs:871`) → only then does axum serve `/ws` and `/mcp`
(`server.rs:901-910`). `Host::start` (`core/mod.rs:597-616`) runs `settle_and_resume`, flushers,
`load_bots`, `rebuild_dedupe`, the memory sampler, `timers::start` and the pressure monitor. The key
store opens lazily on first use (`core/mod.rs:813-830`).

The gate is a new first step of `Host::start`, `approvals::reconcile_at_start`:

1. Close the gate (it starts closed in `Host::open_with_factories`). While closed, open, approve,
   cancel, claim, expire and retry all answer `unavailable` (retryable, nothing ran). Nothing in
   `settle_and_resume` touches approval rows: stale-request closers only close sign-ins and
   session-prefixed requests (`core/actor.rs:1276-1313`, `core/settle.rs:105-128`), never an agent ask.
2. Open the key store eagerly (`Host::keys`). `Keys::Unavailable` → the gate stays closed for every
   approval; retry every 30 s; nothing else in the host waits for it.
3. One SQLite transaction: `UPDATE approvals SET state='unknown', generation=generation+1 WHERE
   state='executing' AND boot != :this_boot`. This happens before any row is read for anything else.
4. Load rows that are `open` or `approved`, plus terminal rows with `log_closed = 0`.
5. Put every thread in those rows' `approval_threads` and every owner into `authority_dirty`.
6. For each such thread, under its authority lock, `reconcile(thread)`:
   - `card_checked` error → stays dirty (unreadable card or log).
   - card missing → withdraw rows that reference it, drop its `approval_authority` row, clear dirty.
   - epoch differs from `approval_authority.epoch` → re-created: withdraw, reset, clear.
   - read the log after `log_seq` (`read_after`, `store/mod.rs`), checked → error keeps it dirty. Any
     authority event in those lines → bump (withdrawing rows). Set `log_seq` to the last seq read and
     clear dirty.
   This reads only the tails of threads with live approvals, never every thread body.
7. Project-target rows: if `Host.inner.projects` is `Err` (`core/mod.rs:422-430`; the file is opened
   once per host start), those rows stay unavailable for this start. **OPEN**: reopen `projects.json`
   on a timer, or leave it to a restart (today nothing reopens it).
8. For each row: the owner's log must hold its `request.opened` (fold `open_requests`, else the log
   tail). An `open`/`approved` row without it is withdrawn (the append after the insert failed). A
   row past `expires_at` becomes `expired`. Terminal rows with `log_closed = 0` get their
   `request.resolved` written (through `Host::append`, owner not fenced) and `log_closed = 1`.
9. Open the gate, start the approvals expiry timer (one task on the nearest `expires_at`, like the
   snooze wake loop, `thread_actions/timers.rs:270`), and spawn a claimer for each `approved` row
   whose threads are clean.

Rows that stay unavailable are retried by the claimer (bounded backoff) and by any later
`mutate_authority` on the same thread, which reconciles under the lock it already holds.

## 4. Lock order (requirement 3)

### 4.1 Every lock that matters, with rank

Lower rank is taken first. "Leaf" means nothing else is acquired while it is held.

| Rank | Lock | Where | Type |
|---|---|---|---|
| 1 | `Inner.command_lock` | `core/mod.rs:308`; held across `execute` (`core/commands.rs:344,463`) except the unlocked list (`:420-428`); `reserve_read` (`core/commands.rs:2101`) then `REFRESH_ADMISSION` (`:500`, leaf) | tokio |
| 2 | waiting for actor reply A(parent) | `ask` (`core/commands.rs:174-188`) | mpsc + oneshot |
| 3 | fence(parent) | `fences` (`core/mod.rs:291`), `fence_lock` (`core/mod.rs:800`); MCP `fence` (`core/mcp_ops.rs:59-77`); actor `end_unstarted_run` (`core/actor.rs:2745`), `finish_run` (`core/actor.rs:2771`) | tokio, per thread |
| 4 | waiting for actor reply A(child) | MCP ops under the caller's fence: `core/mcp_ops.rs:337,471,571,639` | mpsc + oneshot |
| 5 | fence(child) | as rank 3, for a worker thread | tokio |
| 6 | **target locks** (new): `Project(id)` < `Worktree(path)`, then by key bytes | new helper | tokio, per key |
| 7 | **authority locks** (new): one sorted set per task at a time | new helper | tokio, per thread |
| 7.5 | checkpoint `thread_lock` → `lock_for(cwd)` | `checkpoint/mod.rs:268-276,576-578,710-712` | tokio |
| 8 | Projects `ops` | `projects/service.rs:130,471` | std (blocking; call in `spawn_blocking`) |
| 9 | Projects `file` | `projects/service.rs:128,466` | std |
| 10 | thread publish order | `core/mod.rs:340,944`; taken in `append_with` (`:915`), `create` (`:932`), `append_if` (`:956`), `append_decided` (`:973`) | std, per thread |
| 11 | `LaneAStore` per-thread write lock; search `write` connection | `store/mod.rs:145,192`; `search/mod.rs:183,422` | std |
| 12 | store `Slot` (then `slots` write, only in create on an unpublished slot) | `store.rs:495,1915-1931,2005-2006,2030` | std |
| 13 | store `shared` (cards, index connection) | `store.rs:496` | std |
| 14 | KeyStore `db` | `mcp/keys.rs:121,236,251` | std, **leaf** |
| 15 | other leaves | `runtime`, `tokens`, `waiters`, `wait_mode`, `child_reservations`, `live`, `dedupe`, `in_flight` (`core/mod.rs:279-307`); `sessions` → `starting` (`core/mod.rs:618-635`); `engine_groups_hook` → `sessions` (`core/mod.rs:503-515`); lock maps (`fences`, `publish_order`, `LaneAStore.writes`, new maps); `worktree::lease::LEASES` (`worktree/lease.rs:13`, try-only); `ACTIVE_LOCKS` (`worktree/create.rs:103`); MCP `reservations` (`mcp/mod.rs:203`, released before dispatch `:524-560`); P5-M operations `records` (`goat2_mcp_coding@6dc0ef8244 mcp/operations.rs:85`); new `authority_dirty` | std / tokio |

Special cases inside the table:

- `actors` map (`core/mod.rs:280`) is held while `Host::actor` reads the card and spawns
  (`core/mod.rs:856-867`), which takes store ranks 12-13 and `runtime` (`core/actor.rs:343`). Nothing
  holding a store lock calls `Host::actor`, so it sits just below rank 12.
- The core `keys` cache mutex (`core/mod.rs:343`) is held while `KeyStore::open` prunes (`mcp/keys.rs:202`),
  so it sits just below rank 14.
- Depth 1 (workers cannot start children, `core/mcp_ops.rs:258-264`) is what makes ranks 2-5 a total
  order: a parent is never a child, so "parent" and "child" never swap.
- `store.rs` `slots.read` is always released before a slot is locked (`store.rs:880-887,1531-1537,1787-1793`).

### 4.2 Rules for new code

- **R1.** Nothing at rank 6 or above awaits an actor reply. (Ranks 2 and 4 must come first.) The claimer
  never asks an actor; it sends fire-and-forget messages only (`Host::send`, `core/mod.rs:869`).
- **R2.** No task holds two authority sets. Every lock a claim's effect needs is in its one set.
- **R3.** Target keys are acquired in increasing order only. One helper call takes a whole set; a later
  call may only take keys greater than every key already held (the project cascade adds worktree keys
  after its project key).
- **R4.** SQLite (rank 14) is never touched while ranks 10-13 are held: the bump runs after
  `Host::append` returns, never inside an `append_decided` closure.
- **R5.** Approval code takes `fence(T)` only before targets (rank 3/5 < 6). The actor's own approval
  handlers never take their own fence.
- **R6.** In debug builds, a task-local rank stack panics when a lock of equal or lower rank is taken
  (equal rank allowed only inside one helper call). Every test then checks the order.

### 4.3 Proof there is no cycle

A wait-for cycle needs some task to wait for a lock of rank r while holding one of rank ≥ r. Every
acquisition in the current code goes to a strictly higher rank:

- 1 → 2/4: `execute` under `command_lock` asks actors (`core/commands.rs:905-941`).
- 2 → 3 and 4 → 5: an actor handler takes its own fence (`core/actor.rs:2745,2771`).
- 3 → 4: MCP ops ask the child's actor under the caller's fence (`core/mcp_ops.rs:337,471,571,639`).
  The reverse never happens: a child reports with `Host::send` (`core/actor.rs:2972-2978`), and the own
  actor is never asked under the own fence (`core/mcp_ops.rs:743-751`).
- 3/5 → 10-15: `finish_run` appends and updates the runtime under the fence (`core/actor.rs:2839-2847`);
  `checkpoints.after_run` only queues a task (`checkpoint/mod.rs:675`).
- 7.5: captures take `thread_lock` then `lock_for` (`checkpoint/mod.rs:576-578`) and nothing ranked below.
- 8 → 9 (`service.rs:466-472`); 8 → callbacks (4.5).
- 10 → 11 → 12 → 13: `append_with` → `LaneAStore::append` → `Store::append` (`store/mod.rs:225-229`,
  `store.rs:2026-2030,2572,2619`); `SearchingStore` writes the search index after the store's write lock
  is released but under publish order, and reads the card there (`search/wrapper.rs:52-62`,
  `search/mod.rs:422-430`): 10 → 11 → 12/13. Same-rank pairs never meet: no code holds two publish
  orders, two `LaneAStore` write locks or two slots (child validation takes `shared`, rank 13, under the
  parent's slot, `store.rs:2486`).
- 14 is a leaf: `KeyDomain` closures are SQL only (`mcp/keys.rs:236-246,251-256`).

New edges, all increasing:

- open/approve/cancel in the actor: 2/4 → 7 → 14, then 10-13 for the log line.
- claim: 6 → 7 → (7.5) → 8 → 9 → 10-14 → 15; after the CAS the authority set is dropped unless R2 keeps it.
- MCP handler for a direct (unapproved) worktree change: 3 → 6 → 7 → ...
- `mutate_authority` from a command: 1 → (6) → 7 → 10-13 → 14.

Equal-rank sets (targets, authority) are taken in one sorted order by one helper, which is the
classic total order on a set, so two claims or a claim and a mutation cannot wait on each other.

### 4.4 Named scenarios

**Actor shutdown during a claim.** `Host::shutdown` (`core/mod.rs:693-798`) sets `shutting_down` under
`sessions`, releases it, shuts engines, then aborts tracked tasks and waits up to 2 s
(`core/mod.rs:768-788`). Claimer tasks are tracked (`Host::track`, `core/mod.rs:832`). The claimer
checks `is_shutting_down()` under its authority set before the CAS and leaves the row `approved` if
set. Proposal: like `starting`, a `claims_in_flight` registry lets shutdown wait for executing claims
within the engine budget before aborting. An aborted claim drops its tokio guards; a
`spawn_blocking` part already running (store delete, projects write, SQLite) runs to completion;
the row stays `executing` with this boot and becomes `unknown` at the next start (section 3, step 3).
No lock is held while shutdown waits, so it adds no edge.

**ResolveRequest.** `command_lock` (1) → ask actor (2) → `resolve` → authority set (7) → CAS (14) → log
line (10-13). The claimer never waits for the command lock or an actor, so no cycle. Liveness: a long
effect holding the owner's authority set (a cascade) would keep `command_lock` held. So
`resolve` reads the row first without locks: `executing` or `done` → `too_late` at once; otherwise it
waits for the authority set at most 2 s and then answers a passing `busy` refusal (nothing written).

**Project cascade.** `target(Project p)` (6) → list the project's threads from the card index
(`Store::find`, ranks 12-13, released) → for each thread with a managed worktree that the cascade
removes (**OPEN**, see 5.2) add `target(Worktree path)` (6, increasing) → authority set {owner} ∪
project threads (7) → re-check that no thread changed project/workspace (else release and retry, at
most 3 times) → `spawn_blocking(Projects::delete)`: `ops` (8) → `file` (9, short) → callbacks
`thread_ids` / `delete_thread` (4.5). Thread creation into `p` waits on `target(Project p)`, so the
cascade's "threads kept appearing" error (`service.rs:879-881`) cannot fire for host writers.

**Parent change.** Runs in the child's actor (2/4) → `mutate_authority({child, parent})` (7, one
sorted call) → both log lines (10-13) → bump both in one SQLite transaction (14) → update the actor's
`parent` and `Runtime.parent`. The parent's actor is told with `Host::send`, never asked. A claim
holding `{parent, X}` and the detach holding `{child, parent}` order `parent` the same way.

### 4.5 Callbacks that run while a lock is held

| Callback | Lock held | What it may take | Reacquires a held lock? |
|---|---|---|---|
| `append_decided` build (`core/mod.rs:973`, `store/mod.rs` `append_decided`, `search/wrapper.rs:101-117`): actor `write_on_card` closures (`core/actor.rs:1079-1090,3277-3290,3380-3392`), `change_on_card` decide (`core/commands.rs:1710-1734`) | publish order (10), `LaneAStore` write (11) | reads the card; the search wrapper reads the fold (12) | No. New rule: no SQLite, no authority/target lock inside. |
| `runtime_update` closures (`core/mod.rs:1141`) | `runtime` (15) | `watch::Sender::send_if_modified` (`core/actor.rs:2754-2762,2840-2847`) | No. |
| `publish` (`core/mod.rs:987-1004`) | publish order (10) | `live` (15), broadcast send | No. |
| `Projects::while_live` `f` (`service.rs:561-573`) | `ops` (8) | `Host::create` (10-13) | No; the caller took `target(Project)` before. |
| `ProjectThreads::thread_ids` / `delete_thread` (`service.rs:96-102,866-888`) | `ops` (8) | store (11-13), search (11), SQLite bump (14), `runtime` read | Must not take authority locks (would be 8 → 7). The implementation deletes only ids in the authority set the caller already holds (a token passed in) and refuses others; a running thread is refused (PRD projects §4). |
| `KeyDomain` closures (`mcp/keys.rs:236-256`) | `db` (14) | SQL only | No. |
| `EngineGroupsHook` (`core/mod.rs:503-515`, `server.rs:853-868`) | hook + `sessions` | spawns an OS thread | No. |
| projects `live.send_replace` (`service.rs:752`) | `file` (9) | watch send | No. |
| engine IPC `answer_request` in `decline_signin_key` (`core/actor.rs:3600-3621`), called from `finish_run` under the fence (`core/actor.rs:2795-2804`) | fence (3/5) | crosses into the engine process | Not a host lock, but an engine that blocks this answer on one of its own GOAT calls (which waits for the fence) would deadlock across processes. Existing; **OPEN** for lane E to bound it with a timeout. Approvals add nothing here. |
| `LockGuard::drop` (`worktree/create.rs:774-791`) | `ACTIVE_LOCKS` briefly | spawns the unlock | No. |

## 5. Target locks and the external-writer residual (requirement 5)

### 5.1 Who must take which target lock

| Target | Writers that take it (from the check through the effect) |
|---|---|
| `Project(id)` | project `create`/`bootstrap` (new id), `update` (title, root, archive, pin, scripts, defaults), `delete` and its cascade, thread creation into the project (`while_live`), thread moves in/out (both ids, sorted), P5-M `project.delete` claim. |
| `Worktree(path)` (canonical: `fs::canonicalize`, else `worktree::directory::normalize`, as `lease::key`, `worktree/lease.rs:25-28`) | `create_worktree` for the new path **and** for a reused branch checkout `at` (`worktree/create.rs:860-900`); `release_worktree`; `remove_worktree`; handoff / `ChangeThreadWorkspace` (old and new path); inventory cleanup (one path at a time, increasing order if several); P5-K fork carry with `includeUncommitted` (source and new path); the setup script (runs inside create's hold); P5-M `worktree.remove` claim. |

Inside a worktree hold, the claim also: takes `checkpoints.lock_for(path)` (rank 7.5) so a running
capture finishes first; takes the lease with `try_lease` (`worktree/lease.rs:30`; never waits, so it
cannot form a cycle; busy → the claim stays `approved` and retries); and runs a holder check that no
live session (`sessions`, `core/mod.rs:292`), terminal or thread workspace points inside the path.
No holder guard exists yet (P5-W scope lists one, docs/lanes/PART5.md "P5-W"). **OPEN** for P5-W.

`git worktree prune` (`worktree/remove.rs:110`) only drops records of folders already gone, so it takes
no target lock.

### 5.2 Fingerprints

At open, the row stores a digest of what the person is approving: for `worktree.remove`, the
`git status --porcelain=v2` output plus HEAD and branch; for `project.delete`, the project's
`updatedAt`, `workspaceRoot` and its thread id list; for `thread.delete`, the target's epoch and
`appliedSeq`. The claim recomputes it under the target lock; a mismatch withdraws the row ("changed
since you approved"). **OPEN** for P5-M: whether `thread.delete` should withdraw on any new line or only
on new runs. **OPEN** for P5-W/owner: whether a project cascade also removes each thread's managed
worktree (PRD says the project folder stays, prd-src/part5/mcp.md:43; it says nothing about worktrees).

### 5.3 Residual: writers outside the host

Target locks only order host code. Editors, the user's shell, an agent process of another app, or a
program started by an agent can write into a worktree at any time. After the claim's fingerprint check
and before `git worktree remove --force` finishes (`worktree/remove.rs:24-82`), such a write is
deleted without being shown to the person. The host cannot close that window by locking. Host-owned
writers inside the folder (file saves through `files/file_io.rs`, whose own lock is per file,
`files/file_io.rs:743-757`; terminals; engine sessions) are covered by the holder check above, plus:
**OPEN** for P3-F, take `target(Worktree)` around a save into a managed worktree.

**Trash decision.** No owner decision on a trash exists: "trash" and "휴지" match nothing in `docs/`,
`structure/` or the PRD's `prd-src/`. The only trash in the code is the thread store's crash-safety
rename of deleted thread folders to `threads/.trash-<id>-<hex>` (`goat2-thread-store/DESIGN.md:121-128`,
`store.rs:3299-3302`), which is removed at the next start and is not a recoverable trash. **OPEN** for
the owner: should a forced `worktree.remove` (and the PRD's irreversible calls) move the folder to a
recoverable trash, which would turn the residual into "recoverable" instead of "lost"?

## 6. A failed bump (requirement 4)

`mutate_authority` (1.3) sets `authority_dirty` for every id **before** it drops the authority guard
whenever the log append succeeded but the SQLite bump failed, when the append itself failed (a torn
append can leave a complete prefix, `core/actor.rs:3245-3247`), or when the key store is unavailable.
Then:

- Every claim, open, approve and expiry for a row that references a dirty thread first tries
  `reconcile` under the set it holds; if that fails it answers `unavailable` (retryable, nothing ran)
  and the row keeps its state.
- Only a successful `reconcile` (section 3, step 6) clears the mark. Nothing else does, and no path
  releases the lock and carries on with the old version.
- At startup every thread referenced by a live row starts dirty (section 3, step 5).
- `trip_fence` sets the mark too (2.9).
- If the host dies between the append and the bump, the next start finds the event after `log_seq`
  and bumps then. A thread that no live row references needs no bump: no approval can depend on it.

## 7. Lock helper and sweeper

```
lock_set(ids): ids.sort(); ids.dedup();
  arcs = { map.lock(); ids.map(|id| map.entry(id).or_default().clone()) }   // map lock released
  guards = for a in arcs { a.lock_owned().await }                           // increasing order
sweep(): map.lock().retain(|_, a| Arc::strong_count(a) > 1)
```

A task that will wait has cloned the `Arc` under the map lock, so the count is at least 2 while it
waits or holds; the sweeper removes only entries nobody else references, under the same map lock, so
two tasks can never hold different mutexes for one id. For comparison, today's maps never sweep
(`fences`, `publish_order`, `LaneAStore.writes`: `core/mod.rs:291,340`, `store/mod.rs:145`), and the
file write locks use `Weak` (`files/file_io.rs:743-757`). The target lock map uses the same helper.

## 8. Test plan (requirement 6)

### 8.1 Hooks

- **Pause points** in the style of the existing hooks (`worktree/create.rs:1271-1300` `test_hooks`,
  store barriers `store.rs:500-511`): a `cfg(test)` registry of named points; a test arms a point and
  gets `(entered, release)` channels. Points: `claim.{before_targets, after_targets, after_authority,
  after_checks, after_cas, after_resolved_line, mid_effect(i), after_effect, after_done}`;
  `mutate.{after_lock, after_append, before_bump, after_bump}`; `open.{after_insert, after_line}`;
  `resolve.{after_row_read, after_cas}`; `reconcile.{before_read, after_read}`;
  `sweep.{after_count}`; `gate.{before_unknown, before_open}`.
- **Faults**: a key store fault switch (fail the next N transactions; open as `Unavailable`), the
  existing store faults (`store.rs:64-80`, e.g. `fail_log_reads`, `fail_delete_index`), the projects
  folder-sync fault (`projects/service.rs` `fail_dir_sync`), and file-level damage: a garbage line in
  `goat.jsonl` (store marks it `Corrupt`), an unreadable `card.json`, invalid `projects.json` (makes
  `Host.inner.projects` `Err`), `mcp-keys.sqlite` with mode 0644 (`Unavailable`).
- **Clock**: `tokio::time::pause` for timers, and an injected `now_ms` for SQLite deadline compares.
- **Order checker**: the debug rank stack (R6) on in every test; every test under `tokio::time::timeout`.

### 8.2 Cases

1. **Claim vs each mutation, both orders, pausing at every claim point.** Mutations: runtime mode,
   provider instance (expect the store's refusal), archive, workspace change, thread delete (owner and
   target), project update (root, archive), project delete cascade, thread creation into the project,
   worktree create on the same path, an unapproved worktree remove, handoff, cleanup, fork carry,
   parent detach, fence trip, person cancel, agent withdraw, expiry. Mutation first → the claim CAS
   fails on version/fingerprint and the row is `withdrawn` (or `expired`/`cancelled`); claim first →
   the mutation waits for the target or authority lock and then sees the target gone or changed.
   Never: an effect after a committed cancel, or a cancel that reports success after the CAS.
2. **Failed bump.** Fault the bump after the append: the thread is dirty, a claim answers
   `unavailable` and the row keeps its state; clear the fault; the next claim reconciles, bumps,
   withdraws the row. Also: crash (drop the host) between append and bump, reopen, the gate bumps.
3. **Startup gate with unreadable sources.** For each of: unreadable log, unreadable card, invalid
   `projects.json`, unopenable SQLite: start the host with an `approved` row and an `executing` row
   from a fake earlier boot. Expect: the `executing` row is `unknown` before `/mcp` answers; the
   affected `approved` row is never claimed; unaffected rows are claimed after the gate opens; no
   expiry fires before the gate opens (paused clock).
4. **Actor shutdown during a claim.** Pause at `after_cas` and at `mid_effect(1)`; call
   `Host::shutdown`; reopen the data dir. Expect `unknown`, the ask closed with "outcome unknown", no
   second effect, and the store lock released (the existing reopen check, `core/mod.rs:768-788`).
5. **Project cascade during a claim.** A `worktree.remove` claim paused at `after_checks` on a worktree
   of a thread in project P, while a person deletes P: the cascade waits for nothing it should not
   (different targets) but its authority set includes the thread, so one of the two waits on the
   other; both finish; no thread delete runs while the claim holds that thread's set.
6. **Parent change with two authority locks.** Detach child C from P while a claim holds `{P, X}` and
   another holds `{C}`, all paused at `after_authority`, released in every order. No deadlock (timeout),
   rows referencing C or P are withdrawn, `Actor.parent` and `Runtime.parent` updated.
7. **Lock-map sweeper under stress.** 64 tasks × random sorted subsets of 16 ids × 10k rounds with the
   sweeper running every yield: a per-id `AtomicUsize` never exceeds 1 inside the guard, the
   `Arc` pointer for an id never differs between two holders, and the map is empty at the end.
   **OPEN**: add `loom` for an exhaustive model of acquire vs sweep (not a dependency today).
8. **ResolveRequest liveness.** A claim holding the owner's set in a long effect: a person's cancel
   answers `too_late` at once (row read), an approve of another row answers `busy` after 2 s, and other
   UI commands are not blocked longer than that.
9. **Opening through the actor.** The MCP handler drops its fence before asking the actor; a run that
   ends between the two makes the actor refuse with `no_active_run` and no row is inserted.

## 9. OPEN points

1. Who claims: a host task spawned by the owner's actor (proposed) or P5-M's operation (1.2).
2. The answer input text at finish/cancel/expire (1.2).
3. Lane C contract fields for parent change and project membership change (2.2, 2.3).
4. Archive withdraws the owner's open approvals (2.8).
5. Permission profiles and a global authority version (2.10).
6. Reopening an unreadable `projects.json` without a restart (3, step 7).
7. Engine IPC under the fence has no timeout (4.5); existing, lane E.
8. Holder guard for worktrees (5.1), P5-W.
9. `thread.delete` fingerprint scope; whether a project cascade removes managed worktrees (5.2).
10. P3-F file saves into managed worktrees taking the target lock (5.3).
11. Owner trash decision (5.3).
12. Shutdown budget for executing claims (4.4).
13. Retention of `unknown` rows (proposal: 7 days, the person can see them; `KeyDomain::prune` must
    never drop a row whose outcome is open, `mcp/keys.rs:52`).
14. `loom` for the sweeper model (8.2 case 7).


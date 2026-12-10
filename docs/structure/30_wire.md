# 30 Wire

## Host ↔ UI — `crates/goat2-contracts/src/subscribe.rs`
WebSocket on 127.0.0.1 with a token. JSON frames, `type` tag, camelCase fields.

| Client → host | |
|---|---|
| `subscribe_cards {subId, after?: CardCursor, includeRemote?}` | card list, rail counts, inbox; `includeRemote: true` also sends remote machines' cards (R-D), absent = local only |
| `subscribe_thread {subId, threadId, after?: ThreadCursor}` | replay → `thread_caught_up` → live |
| `read_page {reqId, threadId, before, limit}` | scroll up |
| `resync_item {subId, itemId}` | offset mismatch on streamed text |
| `unsubscribe`, `pong` | |
| `send_input {threadId, text, mode, attachments?}` | command |
| `start_thread {kind, title?, botId?, parent?, modelSelection, cwd?, text?, mode?: async\|wait}` | command |
| `stop_thread`, `resume_queue {threadId}` | command (next user send also releases a hold) |
| `resolve_request {threadId, requestId, outcome, text?, answers?}` | command; unknown runs: kind `resend`, outcome `resend\|dropped` |
| `archive_thread`, `rename_thread`, `create_bot {name, purpose, face, modelSelection}` | command |
| `edit_queued`, `cancel_queued`, `reorder_queued {threadId, inputIds}`, `promote_to_steer` | command, only while the input is queued → `input.changed` (v1 queue parity) |
| `change_thread {threadId, modelSelection?, runtimeMode?, followUpMode?}` | command → `thread.changed`, from the next run |
| request kind `decision` | `request.opened` with options `{id, label, consequence?}`; answered by `resolve_request {optionId}`; silence never approves |
| every command: `reqId` + `clientRequestId` | host dedupes: same id + same args → first `command_result` again, no new line; same id + other args → `idempotency_conflict`; a deduplicated reply carries the current frame's `reqId` with the first result; `input.accepted` stores the id so it survives restarts |

| Host → client | |
|---|---|
| `cards_reset {reason, epoch, machine?}`, `card_changed`, `card_removed`, `cards_caught_up {cursor, remotesTruncated?}` | `machine`: drop only that machine's cards (its new epoch); `remotesTruncated`: machines whose cards the host sends only in part |
| `thread_reset {reason, epoch}`, `thread_event {line}`, `thread_caught_up`, `page` | |
| `text_append {itemId, offset (UTF-16), text}` | live text only, never stored |
| `command_result {reqId, ok, value?, error?}` | the one reply to every command; `error` is v1 `AgentSurfaceError` shape (code `not_found|conflict|permission_denied|failed_precondition|resource_exhausted|internal`, `reason` = domain code like `thread_not_found`, `idempotency_conflict`, `child_budget`) |
| `bot_changed {bot: BotProfile}`, `bot_removed` | on the cards stream |
| `error` | |

Reset reasons: `epoch_changed | invalid_cursor | thread_missing | too_far_behind` (128 events / 1 MiB).

## Agent → host: MCP — PRD `part1/mcp.md`
HTTP on 127.0.0.1, `rmcp`, GOAT v1 agent-surface shape: listing shows `goat_describe` + `goat_call`;
result `ok | error | needs_human`. Token per (thread, process generation); caller = the thread's
active run at call time. Paths are the catalog in `crates/goat2-host-mcp-catalog` (JSON under `src/catalog/` plus `src/registry.json`); `goat_describe {query}` searches them. The first eleven were `surface.describe`, `surface.call`, `thread.start|send|read|list|wait|stop`,
`thread.report_result` (worker → parent `child.reported`, v1), `user.send`, `request.ask` (with options = decision). Deferred: `thread.watch`, agent `queue.*`. `thread.start` takes `mode: async|wait` (default async, v1 semantics: Stop stops wait-mode children only).

## Cross-thread access, launch placement and argument shapes (MCP-T3, 2026-12-04)

Audit and slices: `docs/lanes/MCP-T3.md`.

- Any thread on this host may `thread.read`, `thread.status`, `thread.wait` and `thread.turn_diff` any other local thread (GOAT 1 parity). Capability, an existing undeleted target and response redaction still apply. A wait on a thread that is not the caller's child is an observer: it never takes the parent's completion wake and never puts the target in the caller's Stop cascade. `task.read`, `thread.diff` and the workspace paths stay owner-scoped.
- Any thread may `thread.send` to any local thread. The send is refused when the target is archived (checked when the input is written), when it would exceed the runtime mode the sender holds (checked against both the target card and the mode its active run started with), and when the target holds a person's Stop and the sender is neither its parent nor its launcher. A message from another thread steers by default and keeps its sender attribution. A peer send from a thread that did not launch the target carries the internal `remote-other` request-id prefix, so the same Stop rule applies; a keyed retry finds its first delivery under the older `remote:` key as well. Plan-mode callers stay blocked by the router.
- `thread.launch` and `task.create` file a new thread under the innermost registered project whose root (or a verified linked worktree of it) contains `cwd`; with no `cwd` a local launch uses the caller's project; `scratch: true` skips placement. An explicit `projectId` must hold `cwd`, else `invalid_params` names both. A remote launch resolves `cwd` the same way on the target host. A remote `thread.launch` with neither `cwd` nor `projectId` (nor an existing worktree's path) is refused with `remote_target_folder_required` unless it passes `scratch: true`, which uses that host's default folder outside any project; a new worktree without `cwd` or `projectId` is refused even with `scratch`. The origin checks before sending and the peer again (`require_remote_launch_folder` in `goat2-host-ports`), so the thread never lands in that host's home folder by default. A remote `task.create` without either still uses that host's default folder, and a worktree there is refused early unless that folder has a `.git` entry in it or above (a bogus entry still passes; backlog P2). Results carry the thread's working `cwd` once it is known (the worktree when one is used; absent while the worktree is being prepared).
- `goat_describe` path detail (summary and full) adds `argumentShapes`: one nested shape per argument, rendered from the input schema. A `goat_call` whose arguments do not fit answers `invalid_params` with `details.argument` (the path to the first misfit, unknown keys never echoed) and `details.expectedShape`; `screen.run` and `code.run` omit those details. An unknown `detail` value lists the allowed values.
- `goat_describe` searches a `path` that names no path or resource (detail `full` becomes `summary` for the search; a cursor continues it), refuses `query` with a `path` that is not a resource name, and refuses `limit` outside 1-50. Path and paths default to `full` detail for an outside client and `summary` in a GOAT thread. `goat_call` on an unknown path answers `not_found` with reason `unknown_path`, naming the path and pointing at `goat_describe {query}` (GOAT 1 `describe.ts:264`, `:316-327`, `handlers.ts:39-49`).

## Host → engine
| Engine | Protocol | Where |
|---|---|---|
| Codex | app-server JSON-RPC over stdio, pinned schema `crates/goat2-engine-codex/schema/codex-0.167.0/` | B |
| Claude (Part 2) | `claude` CLI stream-json control protocol (spec in `docs/parity/`) | D → later |
| ACP (Part 2) | Zed `agent-client-protocol` crate | later |

Steer/turn result from a driver: `Accepted | Declined | RefusedUnowned | Unknown` → `input.delivered` outcome `accepted | declined | refused | unknown` (`refused` fails closed: the input leaves the queue).

Cards stream after a deletion: a reconnecting `subscribe_cards` whose cursor predates any card deletion gets `cards_reset` with reason `thread_missing` (store `store.rs`, no tombstones in Part 1).

Remote cards (R-D, owner option B 2026-11-30): `CardCursor` = local `{epoch, cardSeq}` + `remotes?: [{nodeId, epoch, cardSeq}]` (sorted by nodeId, unique, <= 256; the client sends back what it got). Remote cards carry `machine` and the host's seq for that machine (a `remotes` entry is an opaque host position: it keeps rising across that machine's own epoch changes, and its epoch changes only when the host's projection of the machine starts over, e.g. a host restart); they never move the local cursor. The host catches each machine up by a seq range from its per-machine projection. A machine-scoped `cards_reset` (the client drops that machine's cards and its `remotes` entry) goes only to an `includeRemote` subscription (only `includeRemote` clients get it, and they apply it to that machine only; a client that treats every `cards_reset` as a full reset must not set `includeRemote`), never before the first `cards_caught_up` of a cursorless subscription (a subscription that sent a cursor gets, per unservable machine, the reset first, then that machine's cards, then the first `cards_caught_up`), only when that machine's entry is unservable (e.g. after a host restart), and once with no cards after it when the machine leaves the mesh. A machine's own store changing epoch is never a reset: the host sends the differences as `card_changed`/`card_removed`. Later `cards_caught_up` frames carry the whole cursor, never behind an earlier one; for a cursorless `includeRemote` subscription the first one waits for the local store and every reachable machine. A subscription without `includeRemote` (old UIs) gets local cards only, frames unchanged byte for byte.

Remote card links, Detached vs Left (P0-B, owner 2026-12-08): a host keeps a bounded number of remote card links open (`max_active_links` 8 by LRU, plus child and work pools; a working machine is linked while its last status showed work within `WORK_GRACE` 120 s). When this host's own policy closes a link (LRU eviction, `WORK_GRACE` running out, a demotion to summary interest, idle eviction), the machine is **Detached**: the live card stream and its retries stop, the machine's cards, its projection generation and the saved remote cursor `(epoch, seq)` stay on the host, and subscriptions see only `reachable: false` (no `cards_reset`, no `card_removed`, no card dropped). The next link to the same machine resumes the same projection: it resubscribes from the saved remote cursor (or, when the machine's store changed epoch, replays and sends only the differences), so clients get deltas with no wipe and no flicker, and a client's `remotes` entry stays servable. Only **Left** sends the machine-scoped `cards_reset` (`thread_missing`) with no cards after it: the person forgot or disabled the machine, it left the Pen membership, its identity key rotated or was rebound, or the host stops. Detached machines count toward the host's remote machine cap (`MAX_REMOTE_MACHINES` 256, `MAX_HOT_CARDS` per machine); when a new machine needs a place in a full hub, the machine detached longest ago leaves (one Left), and attached machines are never evicted.

Thread counters (P1, owner 2026-12-08): `FleetMachineWork.counters` and `FleetMachineSummary.counters` (`ThreadCounters`, optional, absent from older hosts, never null) carry the host's authoritative counts of its own threads: `running`, `attention` (attention wins), `completed` (not live, not archived, last run finished, any outcome), `completedUnread` and `failed` (subsets of completed), `total` (every stored thread); a relayed card never counts. The owning host keeps them from every card change and removal, rebuilds them from its store at start, after a missed card and every 5 minutes, and steps `counterSeq` once per transition (a run finishing moves running -1 and completed +1 in one step; a rebuild steps only when it repaired drift). `storeEpoch` is the host's card index epoch (new each time the store opens). Clients show these counts instead of counting the cards they hold: they replace their counters when `storeEpoch` differs and otherwise apply only a higher `counterSeq` (never a max of the counts). A new `(storeEpoch, counterSeq)` alone is a `fleet_delta`.

## UI outbox (send-first)
Renderer keeps an outbox keyed by `clientRequestId` (persisted): shows at once, sent once when the socket is up.
No `command_result` before a drop → "Not confirmed" with Resend / Delete; never auto-resend.


## Terminal commands (P3-T, owner 2026-11-29)

`terminal_open` and `terminal_restart` are deduped by `clientRequestId` in their own namespace (a repeat returns the first result with `deduped: true`; other args -> `idempotency_conflict`; reusing a host command's id is not a conflict). `terminal_list` / `terminal_close` / `terminal_clear` are idempotent and not deduped. `terminal_input` / `terminal_resize` are plain frames without `command_result` (high rate; failures arrive as error frames). Terminal commands run outside the host's single command lock so a slow `hc server start` never blocks thread commands.

## agent_cursor server frame (P3-K, owner 2026-11-29)

`agent_cursor {threadId, snapshot: AgentCursorSnapshot}`: ephemeral (never in goat.jsonl or the card), latest-only per target, sent on `subscribe_thread` connections; the current snapshots are replayed after `thread_caught_up`. Coalesced per target to at most one frame per animation tick (~30/s cap). A final hidden/ended snapshot is sent when the run or the target ends, so a stale cursor never lingers after reconnect. v1 equivalent: desktop preview cursor-state events. Contract type: lane C; host side: P3-K.

## Settings frames used by the web client (P5-N, 2026-11-29)

`subscribe_settings` / `update_settings` (lane C 3h-2 contracts): the web client reads and writes thread notification mode and bot alerts through them. Until the host serves them (lane E), the choice stays on the device.

## Desktop notification IPC (P5-N)

`window.goat2Desktop {platform, revealWindow, setNotificationBadge}` over IPC `goat2:reveal-window`, `goat2:set-notification-badge` (Electron main <-> renderer).

## Files and diff frames (P3-F, P3-D, 2026-11-29)

`workspace_list_entries` (command -> `workspaceListing`), `subscribe_workspace` (replace-set per subId), `workspace_watching`, `workspace_changed` (P3-F). Read-only client frames `vcs_diff` / `vcs_patch` answered by `vcs_diff` / `vcs_patch` or an error frame with `reqId`, like `read_page` (P3-D).

## A workspace folder that does not answer (P0 2026-12-05)

Every disk check of a thread's folder on a request path (Files, Git and PR panels, local and from a peer, `git_*`/forge reads, terminals, diffs, checkpoint restores and run starts, MCP workspace tools) runs off the runtime workers through `goat2_engine_api::fs_gate` (re-exported as `goat2_host_worktree::fs_gate`): at most 5 s, at most 2 at once per folder and 256 on the host. A run start whose folder does not answer treats it as overlapping every folder (it waits for every restore), a restore whose folder does not answer refuses, and a restore refuses while a busy thread's folder does not answer. People see it on every client: `host_status.foldersNotResponding` and each fleet `HostSample.foldersNotResponding` (`HostFolderNotResponding`: `path`, `since`, `likelyMacosPermission`, the host's `hint`; at most 32, oldest first, absent when none) list such folders, and the rail's machine warning shows them with the hint. On macOS the hint names the privacy prompt to answer or the Full Disk Access grant for the running `goat2-host`. A folder that did not answer in time (a stuck disk or share, or a macOS privacy prompt nobody answers) answers `workspace_not_responding` (unavailable, retryable) at once while its stuck check has not returned and for 30 s after; the request fails and the host keeps serving. An error frame carries the same reason (`vcs_patch` / `vcs_diff_file_contents` code `workspace_not_responding`).
Every disk check of a thread's folder on a request path (Files, Git and PR panels, local and from a peer, `git_*`/forge reads, terminals, diffs, checkpoint restores and run starts, MCP workspace tools) runs off the runtime workers through `goat2_engine_api::fs_gate` (re-exported as `goat2_host_worktree::fs_gate`): at most 5 s, at most 2 at once per folder and 256 on the host. A run start whose folder does not answer treats it as overlapping every folder (it waits for every restore), a restore whose folder does not answer refuses, and a restore refuses while a busy thread's folder does not answer. A folder that did not answer in time (a stuck disk or share, or a macOS privacy prompt nobody answers) answers `workspace_not_responding` (unavailable, retryable) at once while its stuck check has not returned and for 30 s after; the request fails and the host keeps serving. An error frame carries the same reason (`vcs_patch` / `vcs_diff_file_contents` code `workspace_not_responding`).

## Coding MCP catalog (P5-M, 2026-11-30)

One registry, still reached through `goat_describe` / `goat_call`. The Part 5 coding tools are grouped in the catalog as `projects`, `worktrees`, `thread`, `workspace`, `queue` and `operation` with one adapter per group; aliases keep v1 names (`worktree.status`, `thread.status`, `thread.interrupt`, `thread.configuration_read`), `thread.launch` folds into `thread.start`, agent deletes of a project or another thread answer `needs_human`, every write is keyed and paired with a reconcile read (P5-M).

## Runless approval requests from MCP (P5-M, 2026-11-30)

`Host::ensure_approval_request` (actor seam) opens a deterministic runless request (id derived from the MCP key) for a coding-MCP call that needs a person (`needs_human`, e.g. agent delete of a project or another thread); the same call on retry or after a restart finds the same request instead of opening a second one. It shows in the needs-you dock and inbox like any runless request; the answer is recorded in the keyed MCP state and the call then runs once.

## Screen run (P3-S, 2026-11-30)

`goat_screen_run {code, reset, title, limits}`: direct, authenticated; the live `ScreenRunResult` goes to the caller only (never logged, never keyed). `HostFrame::ScreenState` drives the engine pill. The UI binds a `ScreenInputBinding` on send/start, persisted with `InputAccepted` / `QueuedInput`. Persisted rows are P3-C's narrow `ScreenCell` item (status, action kind, engine, duration, redacted image refs); thumbnails go to the asset store (P3-F `AssetService`). `/screen` WebSocket: mutual nonce + HMAC bootstrap, per-connection generation, 512 KiB JSON / 64 KiB binary chunks.

Peer path `/mesh/cards` (R-D S13; Pen service `goat2`, WebSocket over the service stream): the FIRST host frame is `mesh_hello { hello: MeshHello, machine: MachineRef }` (exactly once; never on the UI socket), then card frames. Client frames `subscribe_cards` (`includeRemote` ignored: no two-hop), `unsubscribe`, `pong`; host frames `card_changed` / `card_removed` / `cards_reset` / `cards_caught_up` / `ping` / `error`, byte for byte as the UI; any other client frame = `error bad_frame`. Never mounted on the UI port.

Mesh identity (R-D, lane C P3-6): `MeshCache.bindings` (disk only) maps device id -> Pen node, trust on first use; a later hello whose device id is bound to a different Pen node is refused (link not opened, cards not shown) and raises `FleetAlertKind::identity`; it is never rebound silently. The person clears a binding from Machines (forget device) to re-pair.

## Thread search (P5-S, 2026-12-01)

`search_threads {query, projectIds?, includeArchived?, titlesOnly?, limit?, offset?}` -> `command_result.value.searchThreads` (`ThreadSearchResults`: `matches` newest first, one best hit per thread with `source` title|user|assistant, `snippet` (240), `messageId`, `messageCreatedAt`, `runId` on answers; `total`, `hasMore`, `nextOffset`, `truncated`, `indexComplete`, `indexProgress`). A read outside the command lock, at most two at once per connection: its `clientRequestId` is reserved with its arguments (another command or other arguments under it answer `idempotency_conflict`), an identical repeat searches again and nothing is replayed (as `workspace_read_file`, `list_worktrees`). Query 2..200 UTF-16 units once trimmed (MCP thread.search's SearchQuery), limit 1..50 (default 50), at most 200 projectIds and absent-only options are the frame's own bounds (else a bad frame; the schema's query minimum is 1 because it cannot express trimming); past 2 running and 8 waiting searches on one connection the answer is `search_busy` (resource_exhausted, retryable); a host with no search index answers `not_available`. `HostClient.searchThreads` sends it; the demo host answers with a substring search.

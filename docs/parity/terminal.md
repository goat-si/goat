# Thread terminal parity (P3-T)

This document specifies how the GOAT v1 thread terminal behaves on the server, on the wire and in the drawer, and how GOAT 2's host terminal frames and lifted drawer compare. v1 rules are read from source and tests; GOAT 2 behaviour is read from the host and web code. Scenario traces are proposed projections, not replay results, except `terminal_frame_bounds`, which runs on both targets (see its entry).

Pinned sources: v1 `916b5ccc1b2b6d4ecd991ab1573172bab8fb1cc4` (unprefixed refs); GOAT 2 `goat2` at `bc32252adad`, which contains `4a5f0e7269d8` and `1241eeef0a8` (`goat2/` refs: every one resolves against that tree, and `goat2/crates/goat2-parity/` refs against the parity lane's branch on it); PRD at goat2-design `77a8776d861a` (`goat2-design/` refs, short behaviour statements only).

## Owner decisions (2026-11-29)

These settle the open questions below where they overlap; the mapping rows they touch are expectations for GOAT 2 after the owning lane's change, not its current behaviour, except R3 (folder check) and R7 (ended-terminal input, overflow notice), whose P3-T changes are on goat2 and described as implemented.

- Input into an ended terminal: **follow v1**. Ignore it without an error (P3-T to change).
- Folder check on open: **follow v1**. terminal_open checks that the folder exists (P3-T to change).
- Input bound: **keep GOAT 2's** 1,024 queued frames, but on overflow send one error frame naming the terminal instead of stopping silently (P3-T to change).

## Scope

In scope: the host terminal service, the WebSocket frames `terminal_open`, `terminal_list`, `terminal_close`, `subscribe_terminal`, `terminal_input`, `terminal_resize`, `terminal_output`, `terminal_exited`, chunked paste, and the lifted drawer. Out of scope: the agent MCP terminal toolkit (R19 notes it only), the mobile terminal (P3-M, `goat2-design/prd-src/part3/sidebar.md:45`), the side chat and the "open as TUI" hand-off.

The two products sit on different process models. v1 runs every PTY itself through node-pty and keeps history files. GOAT 2 runs no PTY: herdr-core (`hc`) keeps terminals alive across host and app restarts and the host attaches to them over a local socket (`goat2/crates/goat2-host-terminal/src/terminal/mod.rs:1-7`, `goat2/docs/DECISIONS.md:21-24`, `goat2-design/prd-src/part3/stack.md:113`). Several differences below follow from that one decision.

## Rules

### R1. Wire surface

v1 exposes eight terminal RPCs (`terminal.open`, `attach`, `observe`, `write`, `resize`, `clear`, `restart`, `close`) and two global streams (`subscribeTerminalEvents`, `subscribeTerminalMetadata`). Open and restart return a session snapshot; attach and observe are streams; write, resize, clear and close return nothing. Each method needs a terminal operate or read scope. **OBSERVED.** Refs: `packages/contracts/src/rpc.ts:609-616`, `packages/contracts/src/rpc.ts:755-756`, `packages/contracts/src/rpc.ts:1805-1849`, `packages/contracts/src/rpc.ts:2160-2171`, `apps/server/src/auth/RpcAuthorization.ts:277-284`, `apps/server/src/ws.ts:3021-3037`.

### R2. Terminal identity

Terminal ids are chosen by the client, trimmed, non-empty and at most 128 characters; the server never allocates them. A session is keyed by thread and terminal id. **OBSERVED.** Refs: `packages/contracts/src/terminal.ts:170`, `packages/contracts/src/terminal.ts:184-189`.

### R3. Open

Open checks that `cwd` exists and is a directory (not found, not a directory and stat failure are distinct errors). Absent `cols`/`rows` default to 120x30. Opening an id that is already running reuses its process (two concurrent opens spawn once); a changed cwd, environment or worktree stops the process, clears history and starts again; an exited or failed session clears history and respawns. **OBSERVED.** Refs: `apps/server/src/terminal/Manager.ts:1401-1413`, `packages/contracts/src/terminal.ts:409-445`, `apps/server/src/terminal/Manager.ts:171-172`, `apps/server/src/terminal/Manager.ts:2154-2301`, `apps/server/src/terminal/Manager.test.ts:123-138`, `apps/server/src/terminal/Manager.test.ts:1605-1623`.

### R4. Attach stream

The first attach event is a `snapshot` (bounded history, status, grid, sequence), or `closed` when a resumed attach finds a closed id. Events that arrive while the snapshot is taken are buffered and dropped when the snapshot already includes them, by sequence. Attach with a `cwd` starts an absent terminal; `resume` never respawns a closed id but recreates an id this server has never seen (after a server restart); `restartIfNotRunning` restarts a stopped one. A close followed by a reopen keeps the stream live: `snapshot`, `closed`, `snapshot`. **OBSERVED.** Refs: `apps/server/src/terminal/Manager.ts:2346-2392`, `apps/server/src/terminal/Manager.ts:2429-2511`, `packages/contracts/src/terminal.ts:207-223`, `apps/server/src/terminal/Manager.test.ts:139-162`, `apps/server/src/terminal/Manager.test.ts:163-183`, `apps/server/src/terminal/Manager.test.ts:248-273`, `apps/server/src/terminal/Manager.test.ts:1885-1921`.

### R5. Client-bounded snapshots

`maxHistoryBytes` makes the snapshot carry only the history the client keeps, starting after any control sequence the cut lands in; the client buffer is 512 KiB. Each later snapshot on the client is a new attach generation: the renderer resets and replays the whole snapshot. **OBSERVED.** Refs: `packages/contracts/src/terminal.ts:6`, `packages/contracts/src/terminal.ts:220-221`, `apps/server/src/terminal/Manager.retainedHistory.test.ts:58-108`, `apps/server/src/terminal/Manager.retainedHistory.test.ts:109-123`, `packages/client-runtime/src/state/terminalSession.ts:161-186`, `packages/client-runtime/src/state/terminalSession.test.ts:297-365`.

### R6. Event vocabulary

Terminal events are `started`, `output`, `exited` (exit code and signal), `closed`, `error`, `cleared`, `restarted` (with snapshot) and `activity` (running subprocess, label, and the shared grid). The attach stream carries the same set with `snapshot` in place of `started`. **OBSERVED.** Refs: `packages/contracts/src/terminal.ts:323-407`.

### R7. Write

Input is non-empty and at most 65,536 UTF-16 units. Writing to an exited terminal is silently ignored; writing to one that is starting or stopped fails with `TerminalNotRunningError`. The drawer drops input until the session runs (each rejection would print an error) and prints a failed write as a `[terminal]` line in the terminal. **OBSERVED.** Refs: `packages/contracts/src/terminal.ts:228-231`, `apps/server/src/terminal/Manager.ts:2691-2729`, `apps/web/src/components/ThreadTerminalDrawer.tsx:113-116`, `apps/web/src/components/ThreadTerminalDrawer.tsx:827-842`, `apps/web/src/components/ThreadTerminalDrawer.browser.test.tsx:419-452`.

### R8. Paste

The surface encodes the whole clipboard text with libghostty's paste encoder (bracketed when the program enabled mode 2004) and hands one string to the drawer, which sends it as one `terminal.write`. **OBSERVED.** Refs: `apps/web/src/terminal/ghostty/surface.ts:747-759`, `apps/web/src/terminal/ghostty/core.ts:557-595`, `apps/web/src/components/ThreadTerminalDrawer.tsx:526-531`. **INFERRED:** a paste that encodes to more than 65,536 UTF-16 units fails the R7 schema and the drawer prints the failure; v1 has no paste chunking.

### R9. Resize and the shared grid

Grids are 1..1000 columns by 1..500 rows. Every attached viewer reports a grid; the smallest viewer per axis owns the PTY size, a resize from a caller that is not attached is ignored while viewers exist, and a viewer leaving can grow the grid again. Size changes reach every renderer on an `activity` event. The drawer retries a failed resize once per attach generation. **OBSERVED.** Refs: `packages/contracts/src/terminal.ts:164-169`, `apps/server/src/terminal/Manager.ts:1005-1070`, `apps/server/src/terminal/Manager.ts:2731-2760`, `apps/server/src/ws.ts:3023-3024`, `apps/server/src/terminal/Manager.grid.test.ts:159-221`, `apps/web/src/components/ThreadTerminalDrawer.browser.test.tsx:362-417`.

### R10. Output flow control

Terminal streams use a byte window of 8 chunks or 64 KiB, released by client acks. When more than 8 MiB is queued for one stream, the server drops the queue and resubscribes with a fresh snapshot (resync), so a slow client sees a new snapshot rather than every chunk. **OBSERVED.** Refs: `apps/server/src/terminal/OutputProtocol.ts:14-98`, `apps/server/src/terminal/OutputProtocol.ts:100-226`, `apps/server/src/terminal/OutputProtocol.test.ts:323-366`, `apps/server/src/terminal/Manager.test.ts:1811-1884`.

### R11. History bounds

The server keeps at most 5,000 lines and 8 MiB per terminal, evicts the oldest output without splitting a code point, never starts retained text inside a control sequence, and never truncates live output. **OBSERVED.** Refs: `docs/internals/terminal-runtime.md:16-21`, `docs/user/terminal.md:3-8`, `apps/server/src/terminal/BoundedTerminalHistory.test.ts:28-113`, `apps/server/src/terminal/Manager.test.ts:540-583`.

### R12. Persisted history and replay safety

History is persisted in coalesced writes and its bounded tail restored on open; clear, restart and close drain writes first. Query and response traffic is stripped from retained history, and the web renderer detaches its PTY writer during replay, so old device queries never make the current shell reply. **OBSERVED.** Refs: `docs/internals/terminal-runtime.md:9-15`, `docs/internals/terminal-runtime.md:23-27`, `docs/internals/terminal-runtime.md:38-43`, `apps/server/src/terminal/Manager.ts:2166-2178`, `apps/server/src/terminal/Manager.test.ts:687-762`, `apps/web/src/terminal/ghostty/core.ts:352-364`.

### R13. Exit

An exit publishes `exited` with exit code and signal; the session stays (status `exited`) with readable history, and observing it does not restart it. Up to 128 inactive sessions are kept; older ones are evicted and treated as closed. The client closes a shell that exits while attached and reopens an ended terminal once on an explicit visit. **OBSERVED.** Refs: `apps/server/src/terminal/Manager.ts:170`, `apps/server/src/terminal/Manager.ts:1441-1475`, `apps/server/src/terminal/Manager.test.ts:1974-2019`, `packages/client-runtime/src/state/terminal.test.ts:92-102`, `packages/client-runtime/src/state/terminal.test.ts:212-221`.

### R14. Close

Close stops the process, persists history, removes the session, publishes `closed` and remembers the key so a resumed attach does not respawn it; `deleteHistory` is optional; a close without `terminalId` closes every terminal of the thread. A close or thread deletion that races a waiting open is not undone by that open. **OBSERVED.** Refs: `apps/server/src/terminal/Manager.ts:1883-1928`, `apps/server/src/terminal/Manager.ts:2907-2929`, `packages/contracts/src/terminal.ts:256-261`, `apps/server/src/terminal/Manager.leaseOrder.test.ts:193-230`.

### R15. Clear and restart

Clear empties history (also while the program keeps printing) and publishes `cleared`; restart stops the process, clears history, starts it again and publishes `restarted` with a snapshot. The drawer's clear shortcut does neither: it writes Ctrl+L to the shell. **OBSERVED.** Refs: `apps/server/src/terminal/Manager.ts:2762-2792`, `apps/server/src/terminal/Manager.ts:2794-2905`, `apps/server/src/terminal/ManagerClearPersistence.test.ts:21-52`, `apps/web/src/components/ThreadTerminalDrawer.tsx:883-886`.

### R16. Metadata and subprocess activity

A metadata stream sends a snapshot, then upserts and removals of terminal summaries, including `hasRunningSubprocess` and a label derived from a polled process table (1 s base interval, backing off). **OBSERVED.** Refs: `packages/contracts/src/terminal.ts:285-321`, `apps/server/src/terminal/Manager.ts:162-166`, `apps/server/src/terminal/Manager.ts:1941-1984`, `apps/server/src/terminal/Manager.ts:2612-2641`, `apps/server/src/terminalMetadataStream.test.ts:25-70`, `apps/server/src/terminal/Manager.test.ts:330-350`.

### R17. Launch environment

The server filters its own runtime variables out of the shell environment, passes only the thread's MCP credential, resolves a provider instance environment (failing closed when the instance is missing), starts bash as a login shell on macOS and retries fallback shells. **OBSERVED.** Refs: `apps/server/src/terminal/Manager.test.ts:1078-1170`, `apps/server/src/terminal/Manager.test.ts:1394-1474`, `apps/server/src/terminal/Manager.test.ts:1508-1533`, `apps/server/src/terminal/Manager.test.ts:1534-1604`, `apps/server/src/terminal/Manager.test.ts:1734-1752`.

### R18. Drawer layout and retention

The drawer is at least 180 px and at most 75% of the window, further capped by the chat column minus header and composer; default height 280 px; at most 4 terminals per group. Drawers stay mounted for up to 10 hidden recent threads plus the active one. **OBSERVED.** Refs: `apps/web/src/components/terminalDrawerLayout.ts:3-31`, `apps/web/src/types.ts:33-35`, `apps/web/src/components/ThreadTerminalDrawer.tsx:1477-1491`, `apps/web/src/components/ChatView.logic.ts:103`, `apps/web/src/components/ChatView.logic.ts:639-668`, `apps/web/src/components/chat/ChatTerminalDrawers.tsx:36-77`.

### R19. Agent terminal toolkit (context only)

Agents have their own MCP entries (list, read, open, write, clear, restart, close) with opener ownership and request keys. They share the manager but not the drawer wire, and Part 3 P3-T does not carry them. **OBSERVED.** Ref: `packages/contracts/src/agentSurface/entries/terminal.ts:20-79`.

## Existing v1 tests and fixtures

v1 has no recorded terminal sessions: node-pty output is not part of the Codex replay fixtures. The usable sources are the manager tests with a fake PTY (`FakePtyProcess.emitData` / `emitExit`, `FakePtyAdapter.spawnInputs`, `createManager`, `openInput`), the output-protocol tests and the drawer browser tests. **OBSERVED.** Refs: `apps/server/src/terminal/Manager.testkit.ts:16-128`, `apps/server/src/terminal/Manager.testkit.ts:180-248`, `apps/server/src/terminal/Manager.test.ts:123-304`, `apps/server/src/terminal/OutputProtocol.test.ts:260-366`, `apps/web/src/components/ThreadTerminalDrawer.browser.test.tsx:203-452`.

GOAT 2 already tests its side against a fake herdr-core that paints `PAINT <id>`, echoes input as `echo:<input>` and can relabel, finish, close streams and refuse attaches; it is compiled for tests only. One ignored test drives a real `hc` in a private state directory. **OBSERVED.** Refs: `goat2/crates/goat2-host-terminal/src/terminal/fake_core.rs:1-3`, `goat2/crates/goat2-host-terminal/src/terminal/fake_core.rs:86-163`, `goat2/crates/goat2-host-terminal/src/terminal/mod.rs:17-20`, `goat2/crates/goat2-host-terminal/src/terminal/tests.rs:397-420`, `goat2/crates/goat2-host/src/ws/mod.rs:1906-1987`.

## GOAT 2 mapping

| v1 rule | GOAT 2 behaviour | Status |
|---|---|---|
| R1 wire surface | Five commands answered by `command_result` (`terminal_open`, `terminal_list`, `terminal_close`, `terminal_clear`, `terminal_restart`), one stream (`subscribe_terminal` → `terminal_output`, `terminal_exited`, `error`) and two plain frames without reply (`terminal_input`, `terminal_resize`); served outside the host command lock (`goat2/crates/goat2-contracts/src/subscribe.rs:336-399`, `goat2/crates/goat2-contracts/src/subscribe.rs:1199-1232`, `goat2/docs/structure/30_wire.md:56-58`, `goat2/crates/goat2-host/src/ws/mod.rs:307-309`). No observe or metadata stream. | deliberate difference for the frame set (`goat2-design/prd-src/part3/sidebar.md:219` lists open, write, resize, close and an output stream); metadata not yet implemented |
| R2 identity | The core allocates the id (`t7`, never reused); the host refuses names and any malformed address. `terminal_open` dedupes its `clientRequestId`: same arguments return the first result with `deduped: true`, other arguments `idempotency_conflict` (`goat2/crates/goat2-contracts/src/terminal.rs:17-29`, `goat2/crates/goat2-host-terminal/src/terminal/service.rs:385-412`, `goat2/crates/goat2-host-terminal/src/terminal/service.rs:695-735`, `goat2/crates/goat2-host/src/ws/mod.rs:2258-2269`). | deliberate difference (hc owns terminals: `goat2/docs/DECISIONS.md:21-24`, `goat2-design/prd-src/part3/stack.md:113`) |
| R3 open | Every open starts a new terminal in herdr-core with GOAT's labels; `cwd` defaults to the thread's folder, an unknown thread is `thread_not_found`, `cols`/`rows` are required (the drawer sends 120x30). The folder is checked before the core with v1's messages and refused as `invalid_request` (`goat2/crates/goat2-host-terminal/src/terminal/service.rs:695-735`, `goat2/crates/goat2-host-terminal/src/terminal/service.rs:1203-1217`); a core failure maps to `not_available`, `invalid_request` or `internal` (`goat2/crates/goat2-host/src/terminal/ws.rs:353-395`, `goat2/crates/goat2-host/src/terminal/ws.rs:152-169`, `goat2/crates/goat2-host-terminal/src/terminal/service.rs:537-556`, `goat2/apps/web/src/state/terminal.ts:18`). | ids: deliberate difference (as R2); reuse-by-id and restart-on-changed-launch-context: not applicable; cwd validation: same (owner decision 2026-11-29; implemented on goat2 by P3-T) |
| R4 attach | `subscribe_terminal` attaches if needed, sends the buffer from `after` in frames of at most 64 KiB, then live output from the same buffer; a cursor from another attach replays from the start with `reset`. It never creates a terminal; an unknown or foreign id ends with an `error` frame. One core attach serves every view (`goat2/crates/goat2-host-terminal/src/terminal/service.rs:821-840`, `goat2/crates/goat2-host-terminal/src/terminal/service.rs:227-247`, `goat2/crates/goat2-host/src/terminal/ws.rs:599-662`, `goat2/crates/goat2-host-terminal/src/terminal/tests.rs:258-283`). | deliberate difference (P3-T contract; cursor resume replaces the per-attach snapshot, `goat2/crates/goat2-contracts/src/terminal.rs:31-44`) |
| R5 bounded snapshots | No `maxHistoryBytes`; the web client keeps v1's 512 KiB replay cap and turns a `reset` or `gap` frame into a v1 snapshot, so the lifted renderer resets as in v1 (`goat2/apps/web/src/state/terminal.ts:152-173`, `goat2/docs/PROVENANCE.md:604`). | same user effect; host transfer differs as R4 |
| R6 events | `terminal_output` with `cursor`, `gap`, `reset`; `terminal_exited` with reason (`exited`, `killed`, `signaled`, `server_stop`, `host_shutdown`, `holder_lost`, `stopped_by_restart`, `core_disconnected`, `not_owned`), exit code and signal; `error` with code `terminal_error` (`goat2/crates/goat2-contracts/src/terminal.rs:46-64`, `goat2/crates/goat2-host/src/terminal/ws.rs:447-461`). No `cleared`, `restarted` or `activity`. | deliberate difference for the shapes; R15 arrives as `reset` and `killed` (see R15); R16 events not yet implemented |
| R7 write | Same bounds, refused with an `error` frame naming only the terminal, never the data (`goat2/crates/goat2-contracts/src/limits.rs:73-75`, `goat2/crates/goat2-host/src/terminal/ws.rs:125-137`, `goat2/crates/goat2-host/src/ws/mod.rs:2136-2183`). Input to an ended terminal is ignored without a frame, as in v1: the service refuses it as ended and the input queue drops that refusal (`goat2/crates/goat2-host-terminal/src/terminal/service.rs:861-877`, `goat2/crates/goat2-host/src/terminal/ws.rs:423-428`). Input is serialized per connection; a full queue (1,024 frames) stops that terminal's input until a new view subscribes and sends one error frame naming the terminal (`goat2/crates/goat2-host/src/terminal/ws.rs:397-445`). | bounds: same; ended-terminal input: same; overflow: the 1,024-frame bound kept, with one error frame naming the terminal (owner decisions 2026-11-29; both implemented on goat2 by P3-T) |
| R8 paste | The web client splits writes into 32 Ki-unit `terminal_input` frames without splitting a surrogate pair, yields every 8 frames, refuses more than 16 Mi queued units, and keeps later writes behind a pending paste; the surface encodes pastes above 128 Ki units in chunks with one outer bracket pair (`goat2/apps/web/src/host/client.ts:423-462`, `goat2/docs/PROVENANCE.md:552`, `goat2/docs/PROVENANCE.md:564`, `goat2/apps/web/e2e/terminal-drawer.spec.ts:168-203`). | deliberate difference (owner decision 2026-11-29 recorded at `goat2/docs/PROVENANCE.md:564`) |
| R9 resize | Same bounds. The host forwards a resize only when it differs from the attach's last known size, and learns sizes others set from the core's resize notifications; it keeps no per-viewer grid (`goat2/crates/goat2-host/src/terminal/ws.rs:114-123`, `goat2/crates/goat2-host-terminal/src/terminal/service.rs:879-897`, `goat2/crates/goat2-host-terminal/src/terminal/service.rs:950-956`, `goat2/crates/goat2-host-terminal/src/terminal/service.rs:1064-1067`). herdr-core decides the grid and reports which attach leads (`crates/goat2-host-terminal/src/terminal/service/resize.rs`). | bounds: same; smallest-viewer grid: not implemented, the core decides |
| R10 flow control | Terminal output has its own per-connection queue of 64 frames; a stream waits on a slow socket and then catches up from the buffer by position, with `gap` when the retained start passed it (`goat2/crates/goat2-host/src/terminal/ws.rs:45-62`, `goat2/crates/goat2-host/src/terminal/ws.rs:463-523`, `goat2/crates/goat2-host/src/ws/mod.rs:287-291`, `goat2/crates/goat2-host/src/terminal/ws.rs:839-909`). | deliberate difference in mechanism (`goat2/docs/PROVENANCE.md:1114`); **INFERRED** same visible result (a fresh view of the retained tail) |
| R11 history bounds | Same limits and rules, ported over bytes (`goat2/crates/goat2-host-terminal/src/terminal/history.rs:1-16`, `goat2/crates/goat2-host-terminal/src/terminal/history.rs:370-470`). | same; positions count bytes, not UTF-16 units (deliberate, `goat2/docs/PROVENANCE.md:1108`) |
| R12 persistence and replay safety | No history files: the core keeps scrollback and paints up to 5,000 lines on attach (`goat2/crates/goat2-host-terminal/src/terminal/service.rs:41-43`, `goat2/crates/goat2-host-terminal/src/terminal/history.rs:9-11`). The renderer's writer detach during replay is kept from v1 (`goat2/apps/web/src/terminal/ghostty/core.ts:352-364`). The host strips no query traffic. | persistence: deliberate difference (as R2); query stripping: not yet implemented on the host (open question 4) |
| R13 exit | One `terminal_exited` per attach with reason, exit code and signal; the ended buffer stays readable for later views, up to 32 ended terminals; `terminal_list` returns live and ended terminals (`goat2/crates/goat2-host-terminal/src/terminal/service.rs:45-46`, `goat2/crates/goat2-host-terminal/src/terminal/service.rs:276-296`, `goat2/crates/goat2-host/src/terminal/ws.rs:689-697`, `goat2/crates/goat2-host-terminal/src/terminal/tests.rs:56-143`). The drawer closes a terminal after its final exit (`goat2/apps/web/e2e/terminal-drawer.spec.ts:139-166`). | same; retention count differs (32 vs 128), no recorded decision |
| R14 close | Kills an owned live terminal, succeeds on an ended one, refuses a foreign one with `not_allowed`; open views get `terminal_exited` `killed` (`goat2/crates/goat2-host-terminal/src/terminal/service.rs:899-912`, `goat2/crates/goat2-host/src/ws/mod.rs:1965-1987`). No `deleteHistory` and no close-all frame; archiving or deleting a thread closes its terminals through `close_thread`. | single close: same; thread deletion closing its terminals: same |
| R15 clear and restart | `terminal_clear` (v1 `terminal.clear`) drops the host's buffer of a terminal GOAT owns, live or ended, under a new cursor epoch, so every open view gets an empty `terminal_output` with `reset` (v1's `cleared`) and an older cursor reads a reset; nothing reaches the program. herdr-core keeps its own scrollback, so a later attach (host restart, lost core connection) paints it again (`goat2/crates/goat2-host-terminal/src/terminal/service.rs` `clear`). `terminal_restart` (v1 `terminal.restart`) checks the folder, ends the program of a terminal GOAT owns (live or ended), removes it and runs the same arguments in the same folder with the same labels at the new grid, with empty history and the thread's project environment as `terminal_open` sets it; herdr-core cannot respawn in place and never reuses an id, so the answer's `terminal` has a new `terminalId` and views of the old one get `killed` (v1 keeps the id and publishes `restarted`); a start that fails after the old terminal was removed answers that it was closed and a new terminal must be opened; deduped by `clientRequestId`; a session's terminal hand-off is refused (`goat2/crates/goat2-host-terminal/src/terminal/service.rs` `restart`). The drawer's Ctrl+L is still written as input (`goat2/apps/web/src/components/ThreadTerminalDrawer.tsx:883-886`). New in GOAT 2: a kept terminal whose program was lost reports `signaled` and the same subscription follows the core's new shell with `reset` (`goat2/crates/goat2-host/src/terminal/ws.rs:525-593`, `goat2/crates/goat2-host/src/ws/mod.rs:2068-2121`). | Ctrl+L: same; clear: same, except a later attach repaints herdr-core's scrollback; restart: new terminal id instead of v1's same id; v1's `cwd`/`env` overrides not taken; no drawer caller (v1 has none) |
| R16 metadata | `terminal_list` on request only; the summary carries `live` and the core's `title`, and the seam reports `hasRunningSubprocess` as `live` (`goat2/crates/goat2-host/src/terminal/ws.rs:245-265`, `goat2/apps/web/src/state/terminal.ts:44-60`). | not yet implemented (no push stream, no subprocess activity) |
| R17 environment | herdr-core starts the program with `no_parent` from its own login environment; the host passes argv, cwd, labels and size, and an environment: the project's for a thread terminal (R15), and for the thread's own TUI launch one variable naming its relay socket (`goat2/crates/goat2-host-terminal/src/terminal/service.rs:570-581`, `goat2/crates/goat2-host-terminal/src/terminal/service.rs:673-676`, `goat2/crates/goat2-host-terminal/src/terminal/service.rs:1218-1226`). | deliberate difference (as R2); credential scoping: open question 5 |
| R18 drawer | Drawer, layout and group cap lifted verbatim; up to 3 hidden recent drawers, or 10 when their terminals are running or were typed into (`goat2/scripts/v1-lift.d/terminal.txt:1-3`, `goat2/apps/web/src/components/ChatView.logic.ts:2`, `goat2/apps/web/e2e/terminal-drawer.spec.ts:39-135`). | layout and 4 per group: same; 3 recent drawers: deliberate difference (`goat2-design/prd-src/part3/sidebar.md:39`) |
| R19 agent toolkit | MCP `terminal.list`, `read`, `open`, `write`, `clear`, `restart` and `close` exist (`crates/goat2-host-mcp/src/mcp/outside_client.rs`). | implemented since; opener ownership not compared |
| new | Ownership: the host lists, attaches, writes and closes only terminals labelled with its data dir and a thread, and detaches at once when a terminal loses those labels (`not_owned`) (`goat2/crates/goat2-host-terminal/src/terminal/service.rs:1-8`, `goat2/crates/goat2-host-terminal/src/terminal/tests.rs:145-257`, `goat2/crates/goat2-host/src/ws/mod.rs:2040-2049`). | new in GOAT 2, no v1 counterpart (v1 owns its PTYs) |

## Parity scenarios

Traces are **INFERRED** projections, except `terminal_frame_bounds`. The trace vocabulary has one terminal kind so far, `terminal.refused {thread, step, code, terminal?}` with codes `input_empty`, `input_too_long`, `grid_out_of_range`, `bad_frame`, `unknown_terminal`, `cwd_not_found` (`goat2/crates/goat2-parity/src/trace.rs:57-68`, `goat2/crates/goat2-parity/src/trace.rs:263-269`). The other scenarios assume five more: `terminal.opened {thread, terminal, cols, rows}`, `terminal.output {terminal, contains}`, `terminal.reset {terminal}`, `terminal.gap {terminal}`, `terminal.exited {terminal, reason, code?}`. v1 maps `snapshot` to opened or reset, `output` to output, `exited`/`closed` to exited; GOAT 2 maps `command_result.terminal`, `terminal_output` and `terminal_exited`. Output is compared by marker substrings, because the two fakes paint different bytes.

Harness work shared by every scenario below:

- H1. Runner steps and trace mapping for the terminal frames. **Done 2026-11-29 for refusals:** steps `terminal_input`, `terminal_resize`, `terminal_subscribe` and `terminal_open`; the GOAT 2 runner sends them over the host WebSocket and maps each reply (`goat2/crates/goat2-parity/src/goat2_runner.rs:303`, `goat2/crates/goat2-parity/src/goat2_runner.rs:398`, `goat2/crates/goat2-parity/src/goat2_runner.rs:1223`). Output, reset, gap and exit kinds remain.
- H2. Core isolation. `start_host` used to set no `HC_SOCKET`, `HC_SESSION`, `XDG_STATE_HOME` or `GOAT2_HC_BIN`, so a terminal frame would reach the machine's default core (`goat2/crates/goat2-host-terminal/src/terminal/paths.rs:4-7`, `goat2/crates/goat2-host-terminal/src/terminal/service.rs:61-76`). Parity runs must point all four at the scenario's scratch folder first, as the real-core test does (`goat2/crates/goat2-host-terminal/src/terminal/tests.rs:397-420`). **Done 2026-11-29:** every host the goat2 runner starts gets all four in the run's folder (`goat2/crates/goat2-parity/src/goat2_runner.rs:873-880`, `goat2/crates/goat2-parity/src/goat2_runner.rs:947`). With no core on the socket, any core call runs `hc server start` (`goat2/crates/goat2-host-terminal/src/terminal/service.rs:478-493`), and `GOAT2_HC_BIN` names a sentinel script in the run's folder that records each run and exits 1 (`goat2/crates/goat2-parity/src/goat2_runner.rs:886-898`). No scenario step opens a terminal, so a recorded run fails the scenario with an error naming the step the host had last been sent (`goat2/crates/goat2-parity/src/goat2_runner.rs:900-912`, `goat2/crates/goat2-parity/src/goat2_runner.rs:1167-1174`, `goat2/crates/goat2-parity/src/goat2_runner.rs:1430-1432`).
- H3. A fake core binary: move `fake_core.rs` out of `cfg(test)` into a binary beside `goat2-parity-fake-codex`, with a control channel for emit, finish, relabel and close-streams. The alternative is a pinned `hc` 0.1.22 running `/bin/sh` through the open's `shell` argument.
- H4. A thread first: `terminal_open` needs a card (`goat2/crates/goat2-host/src/terminal/ws.rs:373-376`), so each scenario starts a thread. A `start` step without a recording is enough; the loader refuses a terminal step whose thread no earlier step started.
- H5. A v1 terminal mode in the v1 runner. **Done 2026-11-29 for refusals:** `goat2/crates/goat2-parity/v1-runner/ParityTerminalScenarios.integration.test.ts:1-86` decodes each frame with the v1 RPC payload schema and hands a frame that decodes to `TerminalManager` built with `FakePtyAdapter` (`apps/server/src/terminal/Manager.testkit.ts:180-248`). A manager refusal names the terminal its own error carries (`TerminalSessionLookupError.terminalId`, `packages/contracts/src/terminal.ts:464-469`); a decode refusal, whose error names none, names the terminal of the RPC call it answers. Attach events are not projected yet.

### terminal_frame_bounds

- Source: GOAT 2 at `bc32252adad`: `goat2/crates/goat2-host/src/terminal/ws.rs:115-136` (grid and input bounds, input counted in UTF-16 units), `goat2/crates/goat2-host/src/terminal/ws.rs:288-341` (subscribe, input and resize checked before anything is queued), `goat2/crates/goat2-host/src/terminal/service.rs:861-871` (input for a terminal this host has not attached), `goat2/crates/goat2-host/src/terminal/ws.rs:370-372` and `goat2/crates/goat2-host/src/terminal/ws.rs:378-388` (an open's grid checked before its folder), `goat2/crates/goat2-host/src/terminal/service.rs:729` and `goat2/crates/goat2-host/src/terminal/service.rs:1203-1217` (the folder check before the core, owner decision 2026-11-29), `goat2/crates/goat2-host/src/ws/mod.rs:258-279` and `goat2/crates/goat2-host/src/ws/mod.rs:306` (`bad_frame`); v1 `packages/contracts/src/terminal.ts:164-169`, `packages/contracts/src/terminal.ts:194-204`, `packages/contracts/src/terminal.ts:207-222`, `packages/contracts/src/terminal.ts:228-238`, `packages/contracts/src/rpc.ts:1805-1833`, `apps/server/src/terminal/Manager.ts:1401-1413`, `apps/server/src/terminal/Manager.ts:2162`, `apps/server/src/terminal/Manager.ts:2699`.
- Scenario: `goat2/crates/goat2-parity/scenarios/terminal_frame_bounds/scenario.json:1`. On terminal `t1`, which the run never opens: `terminal_input` empty, 65,537 `x`, 32,769 surrogate pairs (65,538 units), 32,768 pairs and 65,536 `x` (both exactly at the bound), and data that is no string; `terminal_resize` 0x24, 80x0, 1001x24, 80x501, and columns given as a string and as a fraction; `subscribe_terminal` 0x24 and 80x501; `terminal_open` 120x0, 1001x30, 1001x30 in a folder that does not exist, and 1000x500 in a folder that does not exist.
- Expect, on both targets: 18 `terminal.refused` in step order. The bounds give `input_empty`, `input_too_long` and `grid_out_of_range`, each naming `t1` (an open names no terminal); wrong types give `bad_frame`; the two inputs at the bound pass it and are refused only as `unknown_terminal`; the open at 1001x30 in a missing folder is refused as `grid_out_of_range`, because both targets check the grid before the folder (GOAT 2 in the open handler before the service; v1 in the RPC payload decode before `assertValidCwd`); the open at 1000x500 passes the grid check and is refused as `cwd_not_found`. GOAT 2's error frames name the terminal and never repeat the input; its `bad_frame` names neither (expectations leave `terminal` out there).
- Result 2026-11-29: GOAT 2 supported, run against `goat2-host` built from `bc32252adad` with the runner's isolated core settings (the sentinel `hc` never runs, so no step reaches a core); v1 supported, run against the export at `916b5ccc1b2`. Both match the expectation.
- Left out, because each needs a live terminal (H3, past the frame checks): the terminal still accepting input after the refusals, input into an ended terminal (ignored on GOAT 2 at `goat2/crates/goat2-host/src/terminal/ws.rs:424-426`, owner decision), the input overflow notice after 1,024 queued frames (`goat2/crates/goat2-host/src/terminal/ws.rs:433-443`, needs a core that stops reading), a subscribe or resize that passes the bounds (v1 ignores a resize of an unknown terminal, GOAT 2 answers `not attached`), and `thread_not_found` (v1's terminal manager has no thread check). Sizes outside u16 are left out too: GOAT 2 refuses them as `bad_frame` while v1 calls them out of range, so both refuse but the codes differ.

### terminal_open_echo_close

- Source: `apps/server/src/terminal/Manager.test.ts:123-162`; `goat2/crates/goat2-host-terminal/src/terminal/tests.rs:56-143`, `goat2/crates/goat2-host/src/ws/mod.rs:1906-1987`.
- Drives: open in thread T at 80x24, subscribe, input `printf ok\r` (fake core: any marker), list, close, list.
- Expect: `terminal.opened {thread:T, terminal:a, cols:80, rows:24}` → `terminal.output {terminal:a, contains:marker}` → listed once and live → `terminal.exited {terminal:a, reason:killed}` (v1: `closed`) → listed as ended (GOAT 2) or absent (v1, removed session).
- goat2-host headless: yes with H1-H4. v1: H5.
- Status: needs-harness-work (H1-H5). The final list differs by design (R13, R14).

### terminal_reattach_cursor

- Source: `goat2/crates/goat2-host-terminal/src/terminal/tests.rs:258-283`, `goat2/apps/web/src/host/client.ts:155-190`; v1 `packages/client-runtime/src/state/terminalSession.test.ts:297-365`, `apps/server/src/terminal/Manager.test.ts:1885-1921`.
- Drives: subscribe, emit A, unsubscribe, emit B, subscribe again with the last cursor; then subscribe with a cursor whose epoch is stale.
- Expect GOAT 2: the second subscription delivers only B with no `reset`; the stale cursor gives `terminal.reset` and A+B. Expect v1: every attach starts with a full snapshot (A+B), each a new generation.
- goat2-host headless: yes with H1-H4. v1: H5.
- Status: needs-harness-work. Compared against the deliberate difference in R4, so the two targets assert different traces.

### terminal_history_bounded_replay

- Source: `apps/server/src/terminal/BoundedTerminalHistory.test.ts:28-95`, `apps/server/src/terminal/Manager.test.ts:540-583`; `goat2/crates/goat2-host-terminal/src/terminal/history.rs:370-470`.
- Drives: emit 6,000 numbered lines plus a CSI sequence that straddles the 5,000-line cut, then subscribe a new view.
- Expect: the replay starts at line 1,001, does not begin inside the CSI, and ends with line 6,000; on GOAT 2 an old cursor before the retained start yields `terminal.gap`.
- goat2-host headless: yes with H1-H4 (the fake core's emit). v1: H5 with `emitData`.
- Status: needs-harness-work. A real core would add its own attach paint (5,000 lines), so use the fake.

### terminal_exit_readable

- Source: `apps/server/src/terminal/Manager.test.ts:1974-2019`, `packages/client-runtime/src/state/terminal.test.ts:212-221`; `goat2/crates/goat2-host-terminal/src/terminal/tests.rs:56-143`.
- Drives: emit marker, finish the program with exit code 3, subscribe a new view, send input.
- Expect: `terminal.exited {reason:exited, code:3}` once; the late view replays the marker and the exit; input to it is silently ignored on both (R7; owner decision 2026-11-29: follow v1). GOAT 2 does this since P3-T.
- goat2-host headless: yes with H1-H4. v1: H5 with `emitExit`.
- Status: needs-harness-work.

### terminal_large_paste_ordered

- Source: `goat2/apps/web/e2e/terminal-drawer.spec.ts:168-203`, `goat2/apps/web/src/host/client.ts:423-462`; v1 `apps/web/src/terminal/ghostty/surface.ts:747-759`.
- Drives: host level: 1 MiB of `x` as 32 Ki-unit `terminal_input` frames, then `\u000c` and `z`, on one connection.
- Expect GOAT 2: the core receives every `x` before the clear and the `z`, in order. Expect v1: the single 1 MiB write is refused (R8, inferred).
- goat2-host headless: yes with H1-H4; the fake core logs input in order. The browser half already runs as Playwright against the web fake host, not against `goat2-host`.
- v1: only the refusal, H5 light.
- Status: needs-harness-work; compares against the deliberate difference in R8.

### terminal_foreign_refused

- Source: `goat2/crates/goat2-host-terminal/src/terminal/tests.rs:145-257`, `goat2/crates/goat2-host/src/ws/mod.rs:1965-1981`, `goat2/crates/goat2-host/src/ws/mod.rs:2040-2049`.
- Drives: preload the core with an unlabelled terminal and one labelled for another data dir; list, close, input, subscribe; then relabel an owned, subscribed terminal.
- Expect: neither foreign terminal is listed; close is `not_allowed`; input and subscribe are `terminal.refused`; nothing reaches the core for them; the relabelled one ends with `terminal.exited {reason:not_owned}`.
- goat2-host headless: yes with H1-H4 (preload and relabel). v1: not applicable.
- Status: needs-harness-work; GOAT 2 only.

### terminal_kept_shell_restart

- Source: `goat2/crates/goat2-host/src/ws/mod.rs:2068-2121`, `goat2/crates/goat2-host/src/terminal/ws.rs:911-961`, `goat2/apps/web/e2e/terminal-drawer.spec.ts:139-166`.
- Drives: close the core stream with `signaled`, send the core's `restarted` event, emit a new paint; then repeat and finish the terminal for good.
- Expect: `terminal.exited {reason:signaled}` → `terminal.reset` with the new paint on the same subscription → input works → final `terminal.exited` with the core's reason; one subscription throughout.
- goat2-host headless: yes with H1-H4. v1: not applicable (v1 restart is an explicit command, R15).
- Status: needs-harness-work; GOAT 2 only.

### terminal_survives_host_restart

- Source: `goat2/crates/goat2-host-terminal/src/terminal/tests.rs:401-532`; v1 `apps/server/src/terminal/Manager.test.ts:248-273`, `docs/internals/terminal-runtime.md:23-27`.
- Drives: open, emit a marker, stop and restart `goat2-host` on the same data dir and core, subscribe with the old cursor.
- Expect GOAT 2: same terminal id, still live, `terminal.reset` (new epoch) whose replay contains the marker. Expect v1: the PTY died with the server; a resumed attach starts a new shell with the restored bounded history.
- goat2-host headless: needs a real `hc` (the fake core lives inside one test process) plus the runner's existing restart support.
- Status: blocked on a pinned `hc` 0.1.22 binary for the runner; `hc` is not on this machine's PATH. The Dev app bundles one (`goat2/docs/PROVENANCE.md:144`). Compares against the deliberate difference in R12.

### terminal_slow_reader_gap

- Source: `goat2/crates/goat2-host/src/terminal/ws.rs:839-909`; v1 `apps/server/src/terminal/OutputProtocol.test.ts:323-366`, `apps/server/src/terminal/Manager.test.ts:1811-1884`.
- Drives: subscribe, stop reading the socket, emit 2 MiB, then read.
- Expect: GOAT 2 delivers well under 2 MiB with a `terminal.gap` and ends at the final position; v1 resyncs with a fresh snapshot. Both end on the retained tail.
- goat2-host headless: yes with H1-H4, if the runner can pause reads (it reads with a 100 ms timeout, `goat2/crates/goat2-parity/src/goat2_runner.rs:966-972`). v1: H5 with the output protocol in the path, more work than the manager alone.
- Status: needs-harness-work.

## Open questions

1. **Settled 2026-11-29, see Owner decisions.** Should `terminal_open` check the folder before asking the core, so a missing folder reads like v1's "Terminal folder does not exist" (`packages/contracts/src/terminal.ts:415-417`) instead of a core error?
2. **Settled 2026-11-29, see Owner decisions.** Input to an ended terminal: v1 ignores it, GOAT 2 returns an error the seam displays. Is that difference intended? The same question covers the input stop after 1,024 queued frames, which has no v1 counterpart.
3. **Settled in code.** Who owns the grid when two views of one terminal differ in size: herdr-core decides and reports the leading attach.
4. Does herdr-core's attach paint replay device queries or replies? v1 strips them on the server; GOAT 2 keeps only the renderer guard.
5. Terminals start from herdr-core's login environment. Is there a rule for what a thread terminal may inherit (v1 passes the thread's MCP credential only, R17)?
6. **Settled: both are implemented (R15).** Clear and restart: are they dropped for Part 3 or pending? The PRD contract list omits them (`goat2-design/prd-src/part3/sidebar.md:219`).
7. **Settled: it does (R14).** Should deleting a thread call `close_thread`, as v1's close-all does on thread deletion?

NOT RUN for everything but `terminal_frame_bounds`: tests, the parity runner (either target), `goat2-host`, herdr-core, v1 servers, builds, installs and model calls; those statements are source and test readings. `terminal_frame_bounds` ran on both targets on 2026-11-29 (above); herdr-core and a real PTY were not run for it.


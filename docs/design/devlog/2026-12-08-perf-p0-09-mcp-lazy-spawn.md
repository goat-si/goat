# PERF-P0-09 slice 2: lazy start and idle reclaim for external stdio MCP servers

Lane: `goat2_r4_mcp_lazy_spawn` (R4 memory and performance gate). Base: `origin/goat2` @ `124cbe6f2`.
Design source: [goat2_perf_mcp_hygiene.md](../../lanes/goat2_perf_mcp_hygiene.md) section 3 (the slice 2 proposal),
reopened by the owner for R4 (section 3.7 there). Rule kept from that lane: **nothing shares an MCP server between
sessions, threads or providers**.

## Problem

A GOAT-configured stdio MCP server is launched by the provider CLI (Codex, Claude, ACP agents) at session start, before
any call, and lives as long as the engine session (up to the 10-minute engine idle stop, longer while the thread
works). A session that never calls the server, or stopped calling it, still holds its process tree and RAM.

## Mechanism

GOAT does not spawn these servers; the provider does, from the launch GOAT passes in `SessionSpec.external_mcp_servers`.
So the only engine-independent place to act is that launch. For a server the user opted in, the host rewrites the
launch to

    <abs>/goat2-acp-mcp-bridge lazy-stdio --idle-secs 120 --cache <data>/cache/mcp-lazy/<hmac>.json -- <command> <args...>

with the same env (no new secret channel; the secret never appears in the arguments). The bridge binary already ships
beside goat2-host on every platform (app bundle, server archive, installers), so there are no packaging changes. The
provider spawns one proxy per (session, server) exactly where it spawned the server; the proxy starts the real server
as its own child, only on demand. Wiring: `crates/goat2-host-core/src/core/mcp_lazy.rs`, called at both resolve sites
in `core/actor/permit.rs` after MCP telemetry recorded the real launch.

Proxy (`crates/goat2-acp-mcp-bridge/src/lazy_stdio.rs`, one event loop):

- **Lazy start.** `initialize` is answered from the schema cache only when the client's `initialize` params
  (protocol version, capabilities, client info) equal the cached ones; the first page of `tools/list` (only when the cached list had no
  `nextCursor`) and `ping` are answered locally. Any other request starts the server, replays the client's own
  `initialize` params (its capabilities included), sends `notifications/initialized` only after a matching answer
  and only if the client sent one, then forwards the queued requests in order.
- **Cold cache.** No matching record (new server, changed launch, another client or client version): the client's
  own `initialize` starts the server at once (today's behaviour) under the same 60 s deadline, and the answers are
  cached.
- **Mismatch is explicit.** If the replayed `initialize` answers another protocol version or other capabilities than
  the session holds, the cache record is deleted, open and queued requests fail with a message saying so, and the
  proxy refuses further calls in that session (a new session starts eagerly). Only server info or instructions that
  differ refresh the cache silently.
- **Cache refresh.** After each lazy start the proxy lists tools itself; a different list rewrites the cache and, when
  the server declared `tools.listChanged`, sends `notifications/tools/list_changed`. A server's own list_changed
  drops the cached list.
- **Cache record.** 0600, atomic write, at most 4 MiB, under a 0700 folder. Its name is HMAC-SHA256 with a random
  per-host key (`cache/mcp-lazy/key`, 0600) over driver, session folder, server name, command, arguments and env
  names and values, so a rotated secret, another folder or another provider gets its own record, and the name reveals
  nothing. The key is written to a private temporary file and published with a hard link, so a concurrent session
  never reads a partial key. Contents: the client's `initialize` params, the server's answer and the tool list; no
  env values.
- **Idle reclaim.** With nothing in flight and no message either way for the idle window (120 s,
  `MCP_LAZY_IDLE_RECLAIM_SECS`; tests pass milliseconds), the proxy closes the server's stdin, SIGTERMs its process
  group, SIGKILLs it after 3 s, and reaps it. The next request starts it again transparently.
- **In flight.** Never reclaimed with an unanswered client request, an unanswered server request, a start in progress,
  or after the session used `resources/subscribe` or `logging/setLevel` (pinned until that server process ends).
  A cancelled request keeps protecting the server until it is answered or 30 s pass.
- **No thundering herd.** Requests that arrive while the server starts wait behind the single start; stopping runs
  inline in the loop, so no request races a half-stopped server.
- **No deadlock, bounded memory.** Each direction has its own writer task; the loop never waits on a pipe. When more
  than 32 MiB wait for one side, or 1024 messages wait behind a start, the loop stops reading the other side
  (backpressure) and keeps serving timers and shutdown. Read-ahead is bounded too: each reader takes a line's size
  from a 32 MiB byte budget per direction (released once the loop handled the line) and hands at most 4 lines ahead,
  so a flood costs at most about 32 MiB read ahead plus 32 MiB queued per direction (plus one line of at most
  16 MiB). On exit, replies already queued get up to 2 s to reach the client.
- **Reserved ids.** A client request whose id starts with the proxy's own prefix is refused, so it can never be taken
  for the proxy's handshake or tool refresh.
- **Failure.** A start that fails, times out (60 s) or a server that exits on its own fails every open and queued
  request with a JSON-RPC error that says so, then backs off (1 s doubling to 30 s, reset after 60 s of healthy run);
  requests during backoff fail at once with the remaining wait. Cached `tools/list` keeps answering.
- **Server requests across restarts.** Server-to-client request ids are rewritten to carry the process generation and
  restored on the way back; a late reply for a stopped server is dropped. Server-sent cancellations are rewritten too.
- **No orphans.** A small reaper (`lazy-reaper`, env cleared) starts first as the leader of a new process group,
  ignores SIGTERM/SIGHUP/SIGINT, and reports ready; only then does the server start inside that group. The reaper holds
  the read end of a pipe only the proxy writes (close-on-exec, so the server never inherits it). If the proxy dies
  for any reason, SIGKILL included, the pipe closes and the reaper SIGTERMs, then SIGKILLs the group. Because it
  leads the group and the proxy reaps it last, the group id cannot be reused while the proxy signals it. It refuses
  to run unless it leads its own group. Client EOF and SIGTERM/SIGHUP/SIGINT stop the server the normal way.
- The proxy never logs message content.

## Scoping

1. **Per server, opt-in**: `HostSettings.mcpLazyStartServers` (empty by default, so every server is eager as before),
   a "Start on demand" toggle on each stdio server in Settings > Skills & MCP. The plan audit (P1) rejected a host-wide
   switch: servers that keep state (open pages, sessions, kernels) would lose it after two idle minutes.
2. **Session capability**: unchanged; servers are resolved only for sessions whose ceiling allows personal vaults.
3. **Thread demand**: each session's proxy starts its server on that thread's first real call and gives it back after
   2 minutes idle.

GOAT 2 has no per-project MCP server settings (servers live in `HostSettings.mcp_servers`), so there is no project tier
to switch. Windows hosts are not wrapped (no process-group stop there yet) and keep the direct launch. A host with no
bridge beside it, or an unreadable cache key, keeps the direct launch and logs a warning.

## Known limits (fix forward)

- MCP telemetry (slice 1) records the real launch, but process attribution only looks at the engine's direct children,
  so a wrapped server shows as the proxy under its category and the real server (a grandchild) is not attributed.
  Fixed 2026-12-10: the proxy (and its subtree) counts for the server its launch names, and no longer for the
  built-in `goat` server ([devlog](./2026-12-10-p4d-idle-engine-mcp-hygiene.md)).
- The proxy and, while a server runs, its reaper cost a few MB each per opted-in server and session.

## Tests

- `crates/goat2-acp-mcp-bridge/tests/lazy_stdio.rs` (real binary, fake server `tests/fixtures/fake_mcp_server.py`):
  cold cache starts on initialize and writes a 0600 record; warm cache answers initialize, tools/list and ping with no
  process, and the first call starts exactly one; the idle server and its child are stopped and reaped, and the next call
  starts a new one; a call longer than the idle window is answered by the same process; 20 concurrent calls while
  stopped give one start; a crash fails the open call and a later call recovers; server request ids round-trip;
  client EOF and SIGKILL of the proxy leave neither server nor grandchild; the reaper refuses outside a group it leads;
  another client misses the cache and starts eagerly; changed capabilities fail the session and delete the record; a
  server that never answers initialize fails the handshake and is stopped; proxy-namespace ids are refused.
- `crates/goat2-host-gateway/src/mcp_servers/lazy.rs` unit tests: only opted-in stdio servers are wrapped, env and
  secrets unchanged and absent from args; record name changes with secret, folder, driver and key; key file 0600 in a
  0700 folder, created once, damaged key is an error.
- `crates/goat2-host-core/src/core/actor/external_mcp_session_tests.rs`: an opted-in server reaches the engine
  through the proxy with its env intact.
- Settings plumbing: contracts round trip/default/absent/null, control keys, UpdateSettings apply and persistence
  (`crates/goat2-host/tests/snooze_settings.rs`), web seam and toggle tests.

## Status

- [x] Plan audit (Terra xhigh): 5 P1, all addressed above (per-server opt-in, keyed full-launch cache name, explicit
  handshake rules, cancel grace, reaper).
- [x] Build
- [x] Code review round 1 (Terra xhigh): 3 P1 (stdin write could deadlock the loop; reaper started after the server;
  cache hit on protocol version alone), 3 P2 (no deadline on a cold handshake; proxy id collision; unbounded start
  queue), 1 P3 (partial key read). All fixed as described above, each with a test where a test can show it.
- [x] Code review round 2 (Terra xhigh): 1 P1 (reader read-ahead was outside the byte bound: up to 64 and 256 lines of
  16 MiB), 2 P2 (cancelling a queued request did not release its bytes; queued replies could be lost at exit).
  Fixed as above (byte budget per direction, 4-line read-ahead; bytes released on cancel; bounded drain on exit).
  Last round under the two-round rule; the fixes were checked by the test suite and the load run below.
  NOT RUN: a dedicated flood test of the memory bound (it is enforced by the semaphore budget, not measured).
- [x] Check (Linux lane VM, 4 cores; first on the commit over goat2 `569536851`, then repeated in full after the
  clean rebase onto goat2 `902441e8a`):
  `cargo check --workspace --tests` 0; `cargo clippy --tests --no-deps -D warnings` on bridge, gateway, host-core,
  host-ports, contracts, host, host-cli 0; `cargo fmt --all --check` 0; `pnpm check:ratchets` 0;
  `node scripts/check-discipline.ts` 0 findings; `check-layers.py --manifests` ok; `cargo test` for
  goat2-contracts, goat2-host-ports, goat2-host-gateway, goat2-acp-mcp-bridge, goat2-host-peer all 0;
  goat2-host-core --lib on `569536851`: 1342 passed, 1 failed (settings descriptor count, already stale on goat2:
  40 expected, 41 there), fixed to 42 and `control::tests` rerun 24/24; on `902441e8a`: 1352 passed, 1 failed,
  `mcp::extra_dispatch::tests::pull_request_watch_rate_limit_and_eight_failures`, which fails the same way on
  plain `902441e8a` without this commit (not touched here); goat2-host tests snooze_settings, remote_settings,
  remote_settings_mcp, mcp_control_extended (counts updated the same way), worktree_restore all pass; web vitest 26/26
  and `pnpm typecheck` 0. Lazy-stdio suite 50/50 under load after each fix round. Red check: with reclaim disabled
  and the reaper replaced, the idle and killed-proxy tests failed. Settings page checked in headless Chromium against
  the fake host.
  NOT RUN: the proxy suite on macOS; a live provider session with a real opted-in server; a flood test of the
  memory bound.
- [x] Deliver: `git push` returned 403 on this machine; the commit goes to the coordinator as a bundle on lidge
  (`/tmp/r4_mcp_lazy_spawn.bundle`, PR body `/tmp/r4_mcp_lazy_spawn_pr_body.md`).

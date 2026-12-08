# goat2_perf_mcp_hygiene — PERF-P0-09: MCP server hygiene

Row PERF-P0-09 (docs/backlog/P0.md): "MCP servers start eagerly per session and are never reclaimed; no per-server
telemetry". Fix direction in the row: telemetry first, then lazy start and idle reclaim behind a switch (default off
until the owner reviews), **no sharing across sessions**. The owner's rule for this lane: nothing here shares an MCP
server between sessions, threads or providers. PERF-P1-09 (an opt-in shared gateway) is out of scope.

- Slice 1 (built here): read-only per-server MCP telemetry in host diagnostics.
- Slice 2 (proposal only, below): lazy start on the first `tools/call` and idle reclaim. The owner decides.

## 1. Measurements (measure first)

The row's claims came from one profiling pass. They were checked on a live GOAT 2 host before any code.

Method: a Linux lane machine running goat2-host nightly 20261204.1 with several Codex threads on 2026-12-04
(16:4x-17:3x UTC). A shell loop sampled the goat2-host process tree once a minute with
`ps -e -o pid=,ppid=,pgid=,sid=,etimes=,rss=,comm=`, so no command lines or environments were read or kept.
Process roles were named from the executable (`/proc/<pid>/exe`) and, for one process, the basename of its script.

| Process (per Codex thread) | Count | RSS each | Started |
|---|---|---|---|
| `codex` app-server (child of goat2-host, own process group) | 1 per thread with a live session (3-4 seen) | 189-214 MB | at session start |
| `node` MCP server (codexclaw plugin `subagent-config`, from the user's Codex config) | 1 per app-server | 53-55 MB | same second as its app-server |
| `codex-code-mode-host` helper (not MCP) | 1 per app-server | 22-24 MB | within 10 s of its app-server |
| GOAT's own `goat` and `goat-direct` MCP servers | 0 processes | in goat2-host | HTTP endpoint inside the host (`McpEndpoint`) |

goat2-host itself was 1.43-1.57 GB RSS. No GOAT-configured external MCP servers were set up on this host, so the only
stdio MCP servers were the ones the user's Codex config brings in, and every Codex thread started its own copy.

Findings, claim by claim:

1. **"Start eagerly per session": confirmed for Codex.** Each app-server started its MCP server in the same second
   it started, before any tool call. Each thread gets its own copy (about 54 MB here); nothing is shared.
2. **"Never reclaimed": not confirmed.** When a Codex app-server stopped, its MCP server and helper exited with it
   in the same one-minute sample, and no orphan was left (none reparented to init or the host's parent). Example:
   app-server 2462494 started 16:46:21Z, was gone by 16:57:33Z, and its `node` MCP child and helper went with it.
   The clean case: a review thread went idle at 16:59:12Z; its app-server (2466078) was last sampled at 17:08:33Z
   and gone at 17:09:33Z, 9.4-10.4 min later, which is the host's 10-minute idle stop, and its `node` MCP child
   (2466195) and helper (2466818) exited in the same minute.
   MCP servers are reclaimed when the engine session stops (host idle stop: `ENGINE_IDLE_STOP_SECS` = 10 min,
   crates/goat2-contracts/src/limits.rs:122). They are not reclaimed while the session lives, however idle the
   server itself is: a thread busy with non-MCP work keeps every one of its servers for the whole session.
3. **"No per-server telemetry": confirmed, plus a gap the row did not name.** Nothing in the host reports MCP
   servers by name, process, memory or calls. Moreover Codex starts each stdio MCP server **in its own process group**
   (pgid = its pid; sampled), while the host's engine memory policy sums RSS by the engine's process group
   (`Host::sample_memory`, crates/goat2-host-core/src/core/mod.rs, `read_os_group_rss_snapshot`). So MCP server
   memory is never counted against the engine memory limit, and never shown.

Two more measured facts the design relies on: tool commands that Codex runs for the agent start in **their own
session** (sid = pid), while MCP servers and the code-mode helper keep the app-server's session; and the engine
process is always a process-group leader (`process_group(0)` in the Codex, Claude and SDK spawners).

## 2. Slice 1: per-server MCP telemetry (read-only)

Where it shows: the host diagnostics snapshot gains an `mcpServers` section, so it is returned by the GOAT MCP path
`host.diagnostics` and by the authenticated `GET /diagnostics` (both call `WsHost::diagnostics_snapshot`).
Nothing is sampled in the background: one process-table read per diagnostics call (coalesced, cached at most 2 s).

What it reports:

- Per server (built-in `goat`; each GOAT-configured external server by its configured name, stdio or http):
  live sessions using it, process count, RSS, oldest process start, calls in total, last call time, and per thread
  the calls, last call, live flag and that thread's processes (pid, start, process count of the subtree, RSS).
- Per live engine session: the engine's other direct children by fixed category (`node`, `python`, `uv`,
  `docker`, `shell`, `codex_helper`, `goat`, `other`) with count, RSS and start. These hold the MCP servers
  that come from the provider's own config (as measured above) and helpers.
- Flags for anything cut by a bound (`processTable: "partial"`, `...Truncated`) and `ambiguous` /
  `root: "unverified"` where attribution was refused.

How it attributes, and its limits:

- Calls come from the host's own item stream: a completed tool item named `<server>.<tool>` (Codex),
  `mcp__<server>__<tool>` (Claude) or `mcp_<server>_<tool>` counts for that server when the thread was given it.
  Each item counts once.
- Processes: only direct children of a verified engine root that share the engine's session are candidates. A
  candidate belongs to a configured stdio server when both its executable (or the script an interpreter runs) and
  its argument text match the launch the host configured. When two children match one server, none is attributed.
  **Limit:** a process started with the same executable and the same argument text as a configured server, under
  the same engine and session, cannot be told apart from it. A server whose launcher rewrites its own process title
  (`npm exec ...`) is not attributed and shows under its category.
- Root identity is (pid, start time), as GOAT 1 does: the root must be the session's process-group leader and must
  have started no later than the session registered, so a reused pid is reported as unverified.

Live check (2026-12-04 17:5x UTC, this machine): the module was pointed at a live Codex app-server with the
user-config `node` MCP server as a configured launch. It attributed exactly that child (1 process, 55.6 MB,
start time matching the sampler) and verified the root; the code-mode helper and a running tool shell were listed
as `codex_helper` and `shell`. The same probe with one different argument attributed nothing.

Privacy: telemetry reads command lines in memory only to compare them with the launch the host configured, as the
stray-process scanner already does. It keeps only keyed SHA-256 digests of the configured command name and
argument text, never the strings, and returns no command line, argument, environment value or executable name: only
server names from settings, pids, times, sizes, counts and the fixed categories above.

GOAT 1 comparison (@916b5ccc1b2): GOAT 1 has process telemetry by role (server-child, provider-root,
terminal-root) with command strings, refused to GOAT thread credentials
(packages/contracts/src/agentSurface/entries/host.ts:13; apps/server/src/diagnostics/ProcessDiagnostics.ts:58-87),
and an agent memory guard that sums RSS by process group (apps/server/src/process/agentMemoryGuard.ts:35-52).
Neither attributes processes or calls to MCP servers. Slice 1 adds that attribution and returns no command
strings, so thread credentials may read it.

## 3. Slice 2 proposal: lazy start and idle reclaim

### 3.1 What it would save, and what decides it

Today a stdio MCP server lives exactly as long as its engine session: it starts with the session, before any
call, and stops with it (section 1). The waste is a server that a busy session never calls, or stopped calling long
ago: about 54 MB per session for the one server measured here, multiplied by every live session and every server.
Slice 1 shows, per server, live sessions, process count, RSS and calls per thread, so the owner can read the
waste directly: a server with processes in many live sessions and few or no calls is the case lazy start pays for;
a server called through the whole session gains nothing.

### 3.2 Mechanism: a per-session stdio proxy owned by that session

GOAT does not spawn these servers: the provider CLI does, from the launch GOAT hands it. Neither provider offers a
lazy or idle option (3.4), so the only place to add one is the launch itself. Proposal:

- For a GOAT-configured stdio server marked lazy, the host hands the provider a launch of a small GOAT proxy
  (`goat2-mcp-proxy`, a Rust binary next to goat2-host) instead of the server, with the server's real launch
  passed to it the same way the provider would pass it (command, args, env; no new channel for secrets).
- The provider spawns the proxy as its own child, per session, exactly where it spawns the server today. **One
  proxy per (thread, process generation, server); nothing is shared between sessions, threads or providers.** The
  proxy starts the real server as its own child in its own process group, never anywhere else.
- Until the first call the proxy answers `initialize` and `tools/list` (and `prompts/list`,
  `resources/list` when the server has them) from a cache of the server's own answers, recorded the last time
  the real server ran with the same launch digest. On the first `tools/call` (or any request it cannot answer
  from the cache) it starts the server, replays `initialize` / `notifications/initialized`, and forwards.
- Idle reclaim: with no request in flight and no message for the idle window, the proxy closes the server's stdin,
  sends SIGTERM to its group, and SIGKILL after a grace period; the next call starts it again. When the provider
  closes the proxy's stdin (session end) the proxy stops the server the same way, so no orphan is left (today's
  measured behaviour).
- The proxy never logs message content (tool arguments can hold secrets) and opens no socket.

### 3.3 Failure modes and the rule for each

1. **Lost server state.** Reclaim kills everything the server held in memory: browser pages and login cookies,
   REPL/Jupyter kernels, open database connections, `resources/subscribe` subscriptions, `logging/setLevel`,
   roots, and any sampling or elicitation in progress. Rule: reclaim is per-server opt-in and never applies while a
   subscription or request is open; a server whose capabilities declare `resources.subscribe` or `logging` is
   never reclaimed automatically.
2. **Servers that must stay up.** GOAT's own browser, screen.run, computer use and code mode tools are served by
   goat2-host over its HTTP MCP endpoint, not as stdio children of the engine, so they are untouched. External
   servers that keep live state (Playwright or Chrome DevTools servers, REPL/notebook kernels, a computer use
   driver like GOAT 1's `cua-driver`) stay eager: a fixed exempt list plus a per-server "keep running" flag.
3. **cwd and secret scope.** The real server must start with the same cwd and environment the provider would have
   given it. The proxy inherits both from the provider's launch, so a lazily started server sees the session's
   cwd and the secrets resolved at session start, same as today; a secret rotated mid-session reaches a restarted
   server only in the next session (same as today). The proxy never re-resolves references.
4. **First-call latency.** `npx` / `uvx` / `docker` servers take seconds to start, sometimes far longer on a
   cold package cache. That cost moves from session start to the first call and must fit the provider's tool-call
   timeout (Codex `tool_timeout_sec`, Claude Code `MCP_TOOL_TIMEOUT`). The proxy fails the call with a clear
   error instead of hanging past it.
5. **Tool list before the first turn.** Providers list tools at startup within their startup timeout (Codex
   `startup_timeout_sec`, default 10 s; Claude Code `MCP_TIMEOUT`, default 30 s). With no cache yet (a new
   server or a changed launch digest) the proxy starts the server eagerly that once. When the live tool list
   differs from the cache it sends `notifications/tools/list_changed` and refreshes the cache; providers that
   ignore that notification see the cached list until their next session.
6. **Crash versus idle exit.** A server that dies on its own fails the call in flight and is started again on the
   next call, with bounded backoff. Providers do not reliably reconnect a crashed stdio server (Claude Code
   anthropics/claude-code#90494, #78726), so the proxy keeping the provider's connection open is itself a gain.
7. **The proxy's own cost.** Each lazy server adds a small proxy process (a few MB); it pays off only for servers
   that are larger and idle. Slice 1's numbers decide which.

### 3.4 What GOAT 1 and the provider CLIs do

- **GOAT 1 @916b5ccc1b2: no lazy start and no per-server idle reclaim.** It reclaims a whole thread's servers when
  the thread goes idle: one shared Codex app-server hosts many threads, and an idle thread is unloaded so the
  app-server shuts down that thread and its MCP servers (apps/server/src/orchestration-v2/Adapters/
  CodexAdapterV2.ts:7373-7374; idle unloads in apps/server/src/orchestration-v2/ProviderSessionManager.ts:1815-1860).
  GOAT 2 reaches the same per-thread granularity by stopping the thread's own app-server. GOAT 1 filters disabled
  and unsupported servers and names them `<name>_goat` (packages/contracts/src/mcpServers.ts:50-100), hands
  them to each provider's own config (packages/provider-core/src/server/goatMcpServers.ts:5-47; Claude:
  apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:795-829), gives ACP a stdio bridge to the GOAT
  HTTP endpoint (packages/provider-acp/src/server/mcpContext.ts:39-74), and attaches the computer use driver as a
  per-thread stdio server `cua-driver` (packages/provider-core/src/server/mcpSession.ts:36-42,110-155). Its
  process telemetry is by role, not by server (apps/server/src/diagnostics/ProcessDiagnostics.ts:58-87).
- **Codex** starts every enabled server concurrently at session start and reports each as starting, ready, failed
  or cancelled (codex-rs/tui/src/chatwidget/mcp_startup.rs; app-server `mcpServer/startupStatus/updated`). A
  stdio server is one long-lived child per connection, reused while the session lives
  (codex-rs/codex-mcp/src/connection_manager.rs). `startup_timeout_sec` (default 10 s) covers start,
  `initialize` and tool discovery. Its keys are `enabled`, `required`, `startup_timeout_sec`,
  `tool_timeout_sec` and `enabled_tools` (https://developers.openai.com/docs/config-file/config-reference); none
  starts a server lazily or stops it when idle. Measured here: each server in its own process group.
- **Claude Code** starts stdio servers when the session launches. `MCP_TIMEOUT` bounds startup (default
  30,000 ms), `MCP_TOOL_TIMEOUT` bounds a call, and `CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT` applies to an idle
  stdio tool connection (https://code.claude.com/docs/en/env-vars; whether it stops the process was not
  confirmed). Tool search defers tool *definitions*, not processes (https://code.claude.com/docs/en/mcp). A stdio
  server that failed or crashed is not reliably reconnected (anthropics/claude-code#90494, #78726).

### 3.5 Switch and rollout (default off)

- A proposed host-wide switch (default off) and a per-server lifecycle `eager` (default) | `lazy` |
  `lazy_reclaim` with an idle window (default 10 min, the engine idle stop). Off means today's direct launch.
- Steps: (0) slice 1 on every host for a week; the owner reads the per-server numbers. (1) Ship the proxy behind
  the switch, off, with tests: isolation (two threads with the same server get two proxies and two servers; a new
  process generation gets new ones; never shared), cold-cache eager path, list_changed, crash restart, no orphan
  when the provider is killed, no message content logged, stateful-capability refusal. (2) The owner turns it on
  for named stateless servers on own hosts. (3) Only then consider `lazy` as a default for servers with a cache
  and no stateful capabilities; `lazy_reclaim` stays opt-in. Rollback: switch off; the next session launches
  directly.
- The owner decides after reading this; no slice 2 code is written in this lane.

### 3.6 Decision (coordinator, 2026-12-05): deferred

Slice 1 landed as `0715fa972` (in the train ending at goat2 `53accadd754`) and ships in Nightly .9. Slice 2 is parked
with this section's design intact; no proxy code is written.

Reopen trigger: after Nightly .9 has run on the fleet for a day, read `mcpServers` from `host.diagnostics` on each
host. The lane comes back with those numbers and this proxy plan (exempt list and per-server opt-in as in 3.3) if
either holds:

- a stdio server has processes in **5 or more live sessions** and averages **at most 1 call per session**, or
- MCP server RSS is **above 500 MB on one host**.

Known slice 1 limits to fix forward before relying on those numbers (review `thr_32c9ae9cc7ddb7799a8c9e9b03e658e2`,
P2): a session registered during a scan can be dropped from telemetry until its next registration; argument matching
accepts extra leading arguments; a child matching several servers is set aside before the ambiguity check; the state
lock is held during the process-tree walk.

### 3.7 Reopened for R4 (2026-12-08): built as a per-server opt-in

The owner reopened slice 2 as the R4 gate. It was built as the proxy in 3.2, as a `lazy-stdio` mode of the
existing `goat2-acp-mcp-bridge` sidecar, with these differences from 3.5: the switch is a per-server opt-in list
`HostSettings.mcpLazyStartServers` (empty by default, so every server stays eager), the idle window is
2 minutes, and lazy start and idle reclaim come together. Design, tests and
limits: [devlog 2026-12-08-perf-p0-09-mcp-lazy-spawn](../design/devlog/2026-12-08-perf-p0-09-mcp-lazy-spawn.md).

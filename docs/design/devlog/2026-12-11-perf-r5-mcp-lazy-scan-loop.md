# Perf-R5: lazy-by-default stdio MCP servers and adaptive background scans

Lane: `goat2_perf-r5-mcp-lazy-scan-loop`. Base: `origin/goat2` @ `074a447b40`.
Builds on PERF-P0-09 ([lazy spawn](./2026-12-08-perf-p0-09-mcp-lazy-spawn.md)).

## Problem

PERF-P0-09 shipped the lazy stdio proxy, but only for servers a person listed in `HostSettings.mcpLazyStartServers`.
That list is empty by default, so on almost every host each user-configured stdio MCP server still started with every
engine session and held its process tree until the session ended. Separately, three host background loops woke on a
fixed timer whether or not the host had anything to do.

## Change

### 1. Stdio MCP servers start on demand by default (Unix)

- New `HostSettings.mcpEagerServers: string[]` (default empty). `core/mcp_lazy.rs` now wraps every user-configured
  stdio server through `goat2-acp-mcp-bridge lazy-stdio` (start on first real call, stop after
  `MCP_LAZY_IDLE_RECLAIM_SECS` = 120 s idle) unless its name is in `mcpEagerServers`. Eager always wins.
- `mcpLazyStartServers` stays in the contract, the settings file and the agent surface. With the default on it adds
  nothing. With the host kill switch `GOAT2_MCP_LAZY_DEFAULT=0` (also `false`, `off`, `no`) the old opt-in
  behaviour comes back: only listed servers are lazy.
- Unchanged: Windows keeps the direct launch (debug log); a host without the bridge or with an unreadable cache key
  keeps the direct launch. The missing-bridge warning is now logged once per process, because with the new default
  every session with a stdio server reaches it.
- Settings plumbing: `update_settings.mcpEagerServers` (absent-only, null invalid), applied in
  `execute_8_9_14.rs`. The agent surface classifies it **agent-writable** like `mcpLazyStartServers`
  (`goat2-host-ports/src/control/settings.rs`: allowlist, descriptor, validation, read). It only chooses when a
  configured server process starts and grants agents nothing. The phone policy keeps it local-UI only.
  `SETTINGS_ACCESS` in `packages/v1/contracts` is lifted GOAT 1 code keyed by GOAT 1's `ServerSettingsPatch`
  and does not classify GOAT 2 host settings, so it is unchanged.
- Settings > Skills & MCP: the per-server "Start on demand" switch now reads and writes `mcpEagerServers` (on =
  not eager), so it shows the real default. The copy now says "turn this off" for stateful servers.
- Unit tests now see only a test bridge set for their own host data dir (`TEST_BRIDGE` is keyed by data dir), never
  one from the environment, from beside the test binary or from another test running in parallel.

Tradeoff (the PERF-P0-09 plan audit rejected a host-wide switch for this reason): a stateful server (open pages,
sessions, kernels) loses its state after two idle minutes unless the person turns "Start on demand" off for it. The
proxy still pins a server after `resources/subscribe` or `logging/setLevel`.

### 2. `AdaptiveScanLoop` (`crates/goat2-host-kit/src/scan_loop.rs`)

A reusable loop with an active and an idle cadence (defaults `ACTIVE_INTERVAL` 1 s, `IDLE_INTERVAL` 30 s,
`IDLE_STREAK_THRESHOLD` 2). Passes are never closer than the active interval. While active, wakes
(`tokio::sync::Notify`) are ignored, so a burst merges into the pass already scheduled. After two passes in a row
that found nothing, the loop waits the idle interval, and a wake cuts that wait at once. `next_pass` changes no state
until it returns, so it can sit in `tokio::select!`.

Wired with each site's own cadence. No site wakes more often than before:

| Site | Before | Active | Idle (after 2 idle passes) | Busy when |
|---|---|---|---|---|
| upload sweep (`host_background.rs`) | 15 min | 15 min | 1 h | the sweep removed something, an upload is in progress, or a run is active |
| external mailbox TTL sweep (`host_background.rs`) | 10 min | 10 min | 30 min | rows were removed (or the sweep failed) |
| provider route monitor (`host_pressure.rs`) | 60 s | 60 s | 5 min | a run is active; a run starting wakes an idle monitor |

- Upload sweep: an abandoned partial upload becomes removable after 1 h and is removed within one idle period after
  that.
- Mailbox: reads already evict expired rows (`goat2-host-mcp/src/external_mailbox/ops.rs`), so a slower idle sweep
  only frees disk later.
- Pressure sampling already has its own adaptive schedule (`pressure_schedule` in `spawn_pressure_monitor`) and is
  unchanged.

## Verification

See the PR body for the exact commands and results on the final head.

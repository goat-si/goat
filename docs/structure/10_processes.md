# 10 Processes

```mermaid
flowchart LR
  subgraph APP["GOAT 2 (Dev).app — Electron"]
    MAIN["main: windows only"]
    R["renderer: apps/web"]
  end
  HOST["goat2-host (Rust bin)"]
  subgraph ENG["one process group per thread"]
    C1["codex app-server"]
  end
  MAIN -- "spawn + supervise, kill group on quit (app-owned)" --> HOST
  R -- "WebSocket 127.0.0.1 + token (30_wire)" --> HOST
  HOST -- "stdio JSON-RPC" --> C1
  C1 -- "MCP HTTP 127.0.0.1 + token" --> HOST
  HOST --> FS[("~/.goat2-dev/ (20_data)")]
```

| Process | Started by | Lives | Notes |
|---|---|---|---|
| Electron main | user | until quit | no thread work; no IPC data path for threads |
| renderer | main | per window | talks to the host directly over WebSocket |
| `goat2-host` | main (app-owned), or the machine's service | until app quit (app-owned), or until the service stops | one per machine (per data dir); stopping it ends this machine's work only, other machines keep running; own process group; exits when stdin closes; writes `host.json` (pid, port, generation) and bumps `<dataDir>/generation` on every start; the app attaches to a live answering host and replaces only a dead or stale one (table below); on start the host settles runs and regenerates the index epoch |
| `codex app-server` | host | per thread; an idle, resumable one is stopped after 30 s (120 s for the focused thread, `ENGINE_IDLE_RECLAIM_*`) | own process group, `nice -n 10` for agent commands, memory limit per group: lane B gives `group_rss_bytes()` + `kill_group()`, host (lane E) samples every 10 s, 8 GiB default, warns at 80 %, over → kill that group only, run `failed` (`memory_limit`), never resent |
| `goat2-pen-rust` | host (`pen_service/supervisor.rs`) | while the host runs | the machine's Pen 2 node; `GOAT2_MANAGED_PEN` can turn the supervision off |

| Build | App | Bundle id | Data dir | Host port |
|---|---|---|---|---|
| Dev (Part 1) | `/Applications/GOAT 2 (Dev).app` | `si.goat.goat2.dev` | `~/.goat2-dev` | 3873 (GOAT v1 uses 3773/3774) |
| Nightly (owner 2026-12-03, `build-dev-app.sh --channel nightly`) | `/Applications/GOAT 2 (Nightly).app` | `si.goat.goat2.nightly` | `~/.goat2` (Release Pen channel, the existing `~/.goat2/pen` node, so the TestFlight phone pairs) | 3874 |
| Stable (`--channel stable`) | `/Applications/GOAT 2.app` | `si.goat.goat2` | `~/.goat2-release` | 3875 |

GOAT v1 Nightly is a separate app with its own data (`~/.goat/desktop-nightly`); nothing is shared.

## Host launch contract (lanes E + G, owner 2026-11-28)
- Shell starts `goat2-host` with env only: `GOAT2_DATA_DIR`, `GOAT2_HOST_PORT` (0 = pick free), `GOAT2_HOST_TOKEN`
  (random per app launch; if absent the host generates one and writes it to `host.json`, mode 0600; an app that attaches reads it there). CLI flags
  are aliases for manual runs only.
- Ready: one JSON line on stdout `{wsUrl, mcpUrl, port, generation}` and `GET /health` = 200.
- One 127.0.0.1 server: `/ws` (UI token), `/mcp` (per-thread tokens), `/health`.
- Quit (app-owned, keep-running off): SIGTERM to the host group, SIGKILL after 5 s; an attached or service host is only disconnected. Crash: kill leftover group, restart with v1 backoff
  (jittered 1–30 s, 5 restarts per 10 min then pause; v1 `DesktopBackendRecoveryPolicy.ts`).
- UI gets `{wsUrl, token}` from preload `window.goat2Host` and connects directly.

## Attach, restart or replace a running host (lane R-L, owner rule 2026-11-29)

The app looks at `<dataDir>/host.json` before it starts a host. Ownership proof is v1's: the host records the app
that started it (one id per data dir, kept in the app's settings `userData/host-owner-id`; `GOAT2_APP_OWNER_ID` →
`host.json` `ownerId`, `/health` `ownerId`, and its start in the
owner log `<dataDir>/server-owner.log`, appended under the store lock). "Proven ours" = `host.json`
ownerId = this app's id, the recorded pid alive with its recorded identity (start time + executable), the owner
log's last line names that start (owner `app:<ownerId>`, instance, generation,
pid, startedAt), and `/health` reports the same pid, instance, owner, ownerId, startedAt, data dir and process group
(pgid = pid; not provable on Windows yet). "Idle" = the host reports no busy thread and installs no runtime, decided by the host itself
(`POST /lifecycle/stop-if-idle`, under the lifecycle lock that also decides a detach).

"Keep running in the background" (`POST /lifecycle/detach`) changes only `owner`, to `service`. The ownerId and the owner
log line stay, so the app that started the host still proves it and replaces it like any host of its own (#7655), with
`x-goat-explicit-stop: 1` because a detached host refuses the plain idle stop. A host started with owner `service` (an
installed service, `goat2-host serve`, `goat2 host restart`) records no ownerId and logs `service`, so no app replaces it.

| Running host (from `host.json` + `/health`) | App start (slice 1) | "Restart GOAT Host…" (slice 1) | Attached, later (slice 2) |
|---|---|---|---|
| none, dead pid, or not answering as itself | start own host | (own host) restart it | same |
| same version, any owner | attach | owned by this run: restart; attached: as the rows below | attach |
| other version, service (`owner: service` without an ownerId) | attach, title "host update needed" | refused, says it runs as the background host | same as slice 1 |
| other version, app-owned, not proven ours (another app's id, no owner record, pid/identity, owner log or `/health` mismatch, Windows) | attach, "host update needed" | refused, says why (`goat2-host stop --data-dir …`) | same as slice 1 |
| other version, proven ours, idle | attach, "host update needed" | replace: host stops itself, its proven group is cleaned, app starts its own | replaced automatically (v1, PRD /lifecycle; `autoReplaceOwnerId` in `apps/desktop/src/hostSupervisor.ts`) |
| other version, proven ours, runs in flight | attach, "host update needed" | offers "Restart After They Finish" (title says so; cancellable); replaced once idle | replaced once idle |
| older goat2-host record (no instance) | never attached or signalled; a start shows "blocked" naming it | refused (no owner record) | same |

## Window and build stamp (lane G, owner 2026-11-28)
- `titleBarStyle: hiddenInset`, macOS buttons at x16 y13 (v1 `DesktopWindowAppearance.ts`), top bar 40px drawn by the UI as
  `-webkit-app-region: drag` (controls `no-drag`), traffic-light area x16..~84 left empty in the desktop build.
- Preload `window.goat2Host = {wsUrl, token, build: {commit, branch, builtAt}}`; Dev builds show the stamp in the top bar.
- `scripts/build-dev-app.sh` skips the test suites by default; with `--with-tests` it refuses unless `pnpm -r typecheck` and `cargo test --workspace --locked` pass.
- Renderer origin: custom scheme `goat2-dev://app` (v1 naming pattern, never v1's `goat` / `goat-dev`); `goat2-dev://app/...` links open in the Dev app (single instance + open-url, lifted from v1). Nightly uses `goat2-nightly://app` and Stable `goat2://app`. Nightly's single-instance lock and Electron user data live in `<data dir>/desktop`, so the apps run at once. The channel is stamped into the bundle's `build-info.json` (`apps/desktop/src/app/desktopChannel.ts`); a bundle without the stamp is Dev. None registers v1's `goat-thread` links. Nightly and Stable update from their own feed in `goat-si/goat2-releases`; Dev has no feed.
- A host that exits 0 before its ready line / `/health` is not restarted ("host not running"); ready-then-exit or non-zero exit restarts with v1 backoff.

- Part 2 (P2-S): OpenCode, Muse and Pi/OmO are driven from Rust (`goat2-engine-opencode`, `goat2-engine-sdk`); Pi/OmO run one `--mode rpc` process per thread. No Node engine helper is left (#5211).
- Part 2 (P2-B): an ACP agent gets GOAT tools over HTTP MCP only if it advertises http AND its flavor prefers HTTP (v1 AcpSessionRuntime.ts:1475-1494); otherwise the driver spawns `goat2-acp-mcp-bridge` as the agent's stdio MCP server. No bridge available = session start fails (never toolless).

## Built-in browser (P3-B, 2026-11-29)

Electron main also runs the built-in browser manager (`apps/desktop/src/preview`: tab life, input, CDP control session) and one sandboxed guest renderer per open browser tab with the guest preload, on partition `persist:goat2-browser` or a browser profile's own `persist:goat2-browser-profile-*` (never the default session). Site permissions are handled in `BrowserPermissions.ts`.

- Part 3 (P3-G): native forge providers run in the host, with credentials bound to each request.

- Part 3 (P3-S): `goat2-screen-cell` starts lazily per thread (one active cell, exits after 10 min idle), at most four at once per machine (a fifth waits with a visible reason), own process group, nice +10, watchdog. One `aside mcp` per machine, started on first use; the Ego browser runs as one short `ego` command per call. Electron main attaches with `desktop_screen_attach` on the host WebSocket (no second host).

- R-D S13/S14: goat2-host registers Pen service `goat2` with its channel node (`<data dir>/pen`) and a loopback delivery listener (16 handshakes, 32 streams per node, 128 total, proof within 3 s); other hosts reach it with `goat2-pen pipe <node> goat2`.

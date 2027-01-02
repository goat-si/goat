# apps/desktop — GOAT 2 Electron shell (lane G)

Main owns windows only (`docs/structure/10_processes.md`). It attaches to a running `goat2-host` or starts one and
keeps it running. On quit it ends a host it owns with its whole process group, unless the person keeps the host
running in the background; an attached host is only disconnected.

## Host contract (owner, 2026-11-28)

| | |
|---|---|
| Start | `goat2-host` with env `GOAT2_DATA_DIR`, `GOAT2_HOST_PORT`, `GOAT2_HOST_OWNER=app`, `GOAT2_SHELL_ENV=desktop`, `GOAT2_APP_OWNER_ID`. No flags; the packaged macOS app starts it through its `<App> Host.app` launcher. Own process group. |
| Token | the host makes one per start; the shell reads it from `host.json` and removes an inherited `GOAT2_HOST_TOKEN` |
| Start line | first JSON line on stdout: `{wsUrl, mcpUrl, port, generation}` |
| Health | `GET http://127.0.0.1:<port>/health` |
| Quit | with work running, asks first (keep it running, stop, cancel). Stop: `POST /lifecycle/stop-if-owned`, SIGTERM to the group, SIGKILL after 5 s |
| Shell gone | host exits when its stdin closes (host side) |
| Crash | shell kills the dead host's leftover group, restarts with GOAT v1's backoff (1 s .. 30 s jittered, 5 restarts per 10 min, then paused; menu **Start Host** retries) |
| Clean exit before ready | exit code 0 before the start line or /health: the host chose to exit (the empty stub does this), so it is not restarted; title says "host not running"; **Start Host** retries |
| Leftovers from an earlier run | host kills the group recorded in `host.json` on start (host side) |
| Thread groups after a crash | each codex app-server has its own group; the restarted host kills the groups it recorded (host side, docs/structure/10_processes.md). The shell only knows the host's own group |
| Renderer | preload gives `window.goat2Host = {wsUrl, token, build, getHostEndpoint, onHostEndpointChanged}`; the UI talks to the host directly |
| Ready | start line **and** `/health` = 200 from the same host process; either alone stays "starting" |

`build = {commit, branch, builtAt, dirty}` (owner 2026-11-28): the Dev UI shows it in the top bar so the
running version is unmistakable. `builtAt` is null when running unpackaged.

## Dev build identity

`/Applications/GOAT 2 (Dev).app`, bundle id `si.goat.goat2.dev`, data `~/.goat2-dev` (Electron's own state in
`~/.goat2-dev/desktop`, logs in `~/.goat2-dev/logs/{desktop,host}.log`), host port 3873. The title bar and
About show the branch and commit the app was built from (`GOAT 2 (Dev) · goat2 <hash>`).

Window: no native title bar. The UI draws the 40px top bar and must keep it a drag region
(`-webkit-app-region: drag`, controls `no-drag`); the real macOS window buttons sit at x 16, y 13 inside
it, so the UI leaves that spot empty (the boards' painted dots are illustrations). The window title is
still set (Window menu, Mission Control, About).

Only the app's own origin (`goat2-dev://app` in the Dev app, or `GOAT2_WEB_URL` when unpackaged) may load in
the window and receive `{wsUrl, token}`; other navigations are refused (http(s) opens in the browser). When the host's
endpoint changes, main pushes it to loaded windows without a reload.

## Built-in browser (lane P3-B)

Main also runs the browser manager (`src/preview/`, lifted from GOAT v1's desktop preview manager without
Effect). Each browser tab is a sandboxed `<webview>` guest in `persist:goat2-browser`, a browser profile's own
partition or an incognito tab's in-memory one; main refuses any other partition and
forces `dist/preview/guestPreload.cjs` into every guest. The app page drives the manager through
`window.goat2Desktop.preview` (v1 `DesktopPreviewBridge` names and channels), which the preload gives only to a page main trusts, and main answers only the main window's top frame on the app's origin. Guest
sign-in popups are native windows, so main keeps its own windows in a set and never loads the app into them.
Differences from v1: `docs/parity/goat2-browser-differences.md`. The tests inject an Electron port and never
import electron.

## Commands

```sh
scripts/build-dev-app.sh            # build origin/goat2 on mac-studio (detached ~/.cache/goat2/devbuild),
                                    # copy back, verify signature + stamp, install, relaunch if it was open
GOAT2_DEVBUILD_HOST=local scripts/build-dev-app.sh   # same, built on this Mac at nice 10
scripts/build-dev-app.sh --no-install                # build this checkout only (lane testing)
pnpm --filter @goat2/desktop test   # desktop tests (node --test), supervisor with a fake host included
pnpm --filter @goat2/desktop dev    # unpackaged: target/debug/goat2-host + apps/web/dist (GOAT2_WEB_URL for vite)
```

Packaged engine, forge and browser helpers use the standalone Node runtime shipped with the app.
Thread shells, terminals, scripts and Antigravity do not inherit `ELECTRON_RUN_AS_NODE`.
The macOS desktop app requires macOS 13.5 or later.

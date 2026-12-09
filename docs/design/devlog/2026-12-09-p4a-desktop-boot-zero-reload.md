# P4-A: desktop boot without blocking stalls or reloads

## Goal
The desktop window appears and loads the web app the moment Electron is ready, never waits for the local host and is
never reloaded when the host comes up or starts again. The renderer binds to the host's authenticated endpoint in
place.

## Baseline & Audit Evidence
Baseline `origin/goat2` at `fb44541de77` (2026-12-09). Inferred from reading code at that commit:

- `apps/desktop/src/main.ts` ran `execFileSync(hostBinary, ["version"])` (timeout 5 s) at module load, before Electron's
  ready event.
- `createWindow()` loaded only once the host was ready or after `LOAD_WAIT_MS` (3 s); `reloadStaleWindows` called
  `webContents.reload()` when a window had loaded without the current server start's `{wsUrl, token}`.
- The ready handler awaited `browserSessions.getSession({environmentId: "default"})` before the first window.
- The preload froze `window.goat2Host = {wsUrl, token, build}` once; the web app read it in `HostProvider`,
  `hostHttpBase`, `fleetControlClient`, `VoiceSettingsPage` and `ComposerVoiceButton`.

## Decisions
- Host version: build-info.json `hostVersion` (writer in P4-0, #4689, still open at the time) is read from the build
  info main already parses; without it an async `goat2-host version` runs. Host starts wait for it, windows do not
  (`apps/desktop/src/app/shippedHostVersion.ts`). The supervisor reads it through a getter at each attach.
- Endpoint contract: `{wsUrl, token, status}`, status `pending` (starting, restarting), `ready` (address and token),
  `down` (blocked, stuck, crash loop, exited, quitting). No address without a token (`apps/desktop/src/app/hostEndpoint.ts`).
  goat2:host-info answers the current one; goat2:host-endpoint-changed pushes changes only to app windows whose top
  frame is on the app origin (`apps/desktop/src/window/appWindowLoader.ts`). A page refused at goat2:host-info never
  listens; an empty push clears the preload's cached endpoint at once.
- Preload: `goat2Host.getHostEndpoint()` and `goat2Host.onHostEndpointChanged(cb)`; the frozen fields stay for older web
  bundles.
- Web: one `WebSocketTransport` per page, `setEndpoint(url, token, waiting)` rebinds in place (drops socket and ticket
  in flight, re-mints with the new token). It shows "connecting" while the host starts and "closed" when it is down,
  matching what the old flow showed before and after its 3 s wait. A web bundle running in an older desktop shell
  keeps the old path (no `onHostEndpointChanged`: offline transport, the shell reloads).
- The default browser session is primed without blocking: a guest `<webview>` attaches only after the page asked
  `preview/ipc.ts` for its config, which awaits the same session under one creation lock.
- Bundling the desktop main entry (objective item 4) is left for a later slice; this one removes the stalls and the
  reload.

## Review round 1 (Grok 4.7, read-only, 2026-12-09)
No P0. Fixed:

- P1: a rebind dropped the old socket without a "closed" state, so HostClient skipped its disconnect cleanup (outbox
  "sending" never turned unconfirmed, retained commands such as delete_thread never settled). setEndpoint now reports
  "closed" before it waits or reconnects; \`transport.test.ts\` puts a HostClient on the transport and checks a retained
  command settles.
- P1: the composer microphone probed once before the host was up and stayed "unavailable". ComposerVoiceButton and
  VoiceSettingsPage probe again on every endpoint change; \`ComposerVoiceButton.test.tsx\` covers it.
- P2: the supervisor's first phase "stopped" read as "down" (offline) while the host start waited for the login shell;
  it is pending now.

Kept, by decision: a new desktop shell with an older web bundle (only possible with GOAT2_WEB_URL pointed at an old
dist) stays offline, because the shell no longer reloads. Packaged apps ship both halves together.

GOAT 1 comparison (reported by the reviewer): v1 creates its main window only after the backend is ready and shows a
small connecting splash until then (\`apps/desktop/src/window/DesktopWindow.ts\` at \`916b5ccc1b2\`), and reads the bearer
token live over IPC. This slice loads the real page at once and binds the token live instead.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_part4_p4a_desktop_boot_zero_reload` | Part 4 lane P4-A | desktop main, preload, web host transport | see PR |

## Verification Proofs
On the branch head (observed):

- `node --test 'src/**/*.test.ts'` in apps/desktop: 1201 tests, 1196 pass, 0 fail, 1 skipped, 4 cancelled. The same 4
  (`preview/BrowserSession.test.ts`, `tray/stopComputerUse.test.ts`) are cancelled on the untouched baseline (1179 tests).
- The new desktop tests (`mainBootNoReload`, `preload.hostEndpoint`) and web tests (`transport.test.ts`,
  `hostSelection.test.ts` P4-A blocks) fail on the baseline sources: 10 of 10 and 6 of 25 fail; all pass on the branch.
- vitest `src/host/transport.test.ts src/host/hostSelection.test.ts src/host/desktopWakeups.test.ts
  src/fleet/fleetControlClient.test.ts src/settings/VoiceSettingsPage.test.tsx
  src/v1/seam/components/chat/ComposerVoiceButton.test.tsx src/host/hostAuthTokenScrub.test.ts`: 7 files, all pass.
- `pnpm --filter @goat2/desktop typecheck`, `pnpm --filter @goat2/web typecheck`, `pnpm check:ratchets` exit 0.

NOT RUN: a packaged app start (timed boot or the ademark harness); the Electron dev app by hand; the full web vitest suite.

## Open Gaps
1. Bundle the desktop main entry (`tsdown`) as its own slice, measured with `scripts/bench/ademark` once P4-0 lands.
2. `readBuildInfo()` still runs three `git` calls synchronously in unpackaged dev runs (packaged builds read the file).

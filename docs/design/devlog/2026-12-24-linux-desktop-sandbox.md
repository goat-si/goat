# Linux desktop: one launcher policy, a visible sandbox state, and corporate CA certificates that survive

## Goal

- GOAT 2 has one Linux launcher policy, the one in the shipped tar.gz.
- `NODE_EXTRA_CA_CERTS` from the launch environment reaches the host and agents, also after an in-place update.
- When the app runs without Chromium's sandbox, the log says so, Settings shows it with one command to copy, and the
  built-in browser asks once before it opens an external page.

## Baseline & Audit Evidence

Baseline `b27963d2f4`. Class C4 (security, launcher, update).

| Finding | Evidence |
|---|---|
| The shipped launcher adds `--no-sandbox` and says so only on stderr | `scripts/release/package-platform-release.ts:320-327` |
| The startup log says GOAT "refused to start" while it runs | `apps/desktop/src/app/linuxSandboxProbe.ts:69,117` |
| A second, stricter launcher is used only by a test | `apps/desktop/scripts/linuxAppImageWrapper.ts:15`, `linuxSandboxProbe.test.ts:8` |
| That unused launcher is the only writer of the variable `DesktopShellEnvironment` reads | `linuxAppImageWrapper.ts:24`, `DesktopShellEnvironment.ts:110-117` |
| The update swap puts an archive copy of `chrome-sandbox` in place of the root-owned one | `prepareInPlaceUpdate.ts:872-888` (`--no-same-owner`) |
| The update relaunch drops every `GOAT2_*` variable, so a value saved only by the launcher is lost again | `swapHelperScript.ts:429,452` |

Observed in Electron 45.7.0 on Linux x64 under Xvfb with a probe app:

- `app.commandLine.hasSwitch("no-sandbox")` is true when the launcher passed the flag.
- A `webRequest.onBeforeRequest` listener installed on the partition before the guest attaches receives the first
  `<webview src>` load with its `webContentsId`. Holding the callback holds the page. `cancel: true` loads nothing and
  emits only `did-stop-loading`, no `did-fail-load`.
- A page answered by an already registered service worker does not reach `onBeforeRequest`. After
  `clearStorageData({ storages: ["serviceworkers"] })` it does.

## Decisions

1. **Policy.** Keep the shipped behaviour: start with `--no-sandbox` when neither the helper nor user namespaces work. A
   refusal would stop working installs on Ubuntu 24.04 and later. Delete `linuxAppImageWrapper.ts`,
   `evaluateLinuxSandboxProbe` and `GOAT2_ALLOW_UNSAFE_NO_SANDBOX`: no shipped code reads them.
2. **CA certificates.** The launcher exports `GOAT2_PRESERVED_NODE_EXTRA_CA_CERTS` when `NODE_EXTRA_CA_CERTS` is set.
   Both relaunch helpers get the path as an argument and export it as `NODE_EXTRA_CA_CERTS` for the relaunched launcher
   only: under `systemd-run --user` the helper does not see the app's environment (audit P1). Launcher and app import the
   variable name from one place.
3. **Source of truth.** The running process has no sandbox exactly when Chromium has the `no-sandbox` switch. The helper's
   owner and mode only explain why and decide which advice to show. The check follows symlinks, like the launcher's
   `stat -Lc` and Chromium itself. A helper on a `nosuid` mount counts as unusable in both: Chromium 45.7.0 finds it, runs it
   and aborts (observed, exit 133), so the launcher used to crash there and the fix command would have led people into it.
4. **Lost after an update.** A small state file in `userData` records the app version that last saw a configured helper. The
   helper counts as lost when it is not configured now and the recorded version differs from the running one.
5. **The updater does not restore the helper.** It runs without root. Moving the old root-owned file into the new version
   would keep an old setuid binary next to a newer Chromium. The app reports the loss and gives the command.
6. **One confirmation, enforced in the main process.** A page gate on each browser partition holds main-frame and iframe
   requests to non-loopback `http(s)` addresses until a native dialog is answered (the certificate prompt is the precedent).
   It covers the first load, links, redirects, popups, history, iframes on local pages (audit P1) and agent tabs. It runs inside the existing per-session dispatcher in
   `egressGuard.ts`, after the agent egress check, because Electron keeps one `onBeforeRequest` listener per session.
   Requests that arrive while the dialog is open share its answer. Cancel is the default button. After Allow the agent
   egress check runs again, because the dialog can stay open for a long time.
7. **"One time".** The answer is stored in the same state file and forgotten once the app starts with a sandbox. A later loss
   asks again. Cancel holds for this run until the person opens an address with the browser's own controls, so a page or an
   agent that tries again cannot raise the dialog in a loop.
8. **Service workers.** While the answer is missing, a partition's service worker registrations are cleared before its first
   guest attaches. Sites register them again.
9. **After Cancel** the tab shows the existing load-failure page with its own text. Its Reload button opens the refused
   address again (a plain reload would bring back the page before it). Agents see `failed` with error code -20. A notice in
   the tab's recent alerts tells them that the page waits for the person, or was refused.
10. **Settings.** One card at the top of Security & System, only while the app runs without a sandbox and only for this
    machine's own scope. States: helper not set up, lost in the last update, helper ready (quit and reopen), `nosuid` drive, no
    usable helper file. The command is offered only for a plain file with one name: it runs as root and must not follow a
    link. A program that already runs as the same user can still change GOAT's folder. The command does not protect from that.
11. **Strings.** One lazy catalog domain, `desktop.sandbox`, in nine languages. The native string sender moves into a lazy
    module so the web entry does not grow.

When the app has a sandbox, no gate is installed and no session behaviour changes.

## Files

| Area | Files |
|---|---|
| Launcher | `scripts/release/package-platform-release.ts`, `linux-desktop-wrapper.test.ts` |
| State | `apps/desktop/src/app/linuxSandboxProbe.ts` (pure), new `apps/desktop/src/app/chromiumSandbox.ts` (state file, status, log) |
| Gate | new `apps/desktop/src/preview/unsandboxedPageGate.ts`, `automation/egressGuard.ts`, `BrowserSession.ts`, `mainSubsystemInstall.ts` |
| Bridge | `ipcChannels.ts`, `mainSettingsBridge.ts`, `preload.cts`, `apps/web/src/env.d.ts` |
| Update | `swapHelperScript.ts`, `handoffPreparedUpdate.ts`, `forceQuitRelaunch.ts` in `apps/desktop/src/updates/` |
| Web | new `settings/ChromiumSandboxCard.tsx`, `SecuritySystemSettingsPage.tsx`, `browser/PreviewUnreachable.tsx`, `V1BrowserTab.tsx`, `desktop/useDesktopStrings.ts`, i18n |
| Docs | `docs/RELEASE.md` |

## Verification plan

Tests first, each seen failing before its fix:

- launcher: runs the real script with a CA path (spaces, unset, empty), the sandbox matrix, and quoted arguments
- relaunch: the real `sh` helper with an empty environment gives the saved path back, bad paths are dropped
- status: sandboxed, not set up, lost after an update, still lost on the second start, helper ready, helper missing, corrupt file
- gate: loopback passes, external waits, one dialog for many requests, cancel, allow is stored, asks again after a sandboxed run,
  blocked agent URLs never open a dialog, a failed dialog refuses
- bridge: untrusted sender gets nothing; preload exposes the method only on trusted pages
- web: card states, copy success and failure, hidden when sandboxed or remote; load-failure text; native strings in nine languages

Then real Electron under Xvfb with the production modules: first load held, cancel, allow, second start. Desktop and web suites,
typecheck, lint, i18n, ratchets, discipline, entry bundle before and after, Light and Dark screenshots.

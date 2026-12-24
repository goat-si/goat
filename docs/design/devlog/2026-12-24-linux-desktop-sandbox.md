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
6. **One confirmation, enforced in the main process.** A page gate on each browser partition holds main-frame and frame
   requests to non-loopback `http(s)` addresses until a native dialog is answered (the certificate prompt is the precedent).
   It covers the first load, links, redirects, popups, history, iframes on local pages (audit P1),
   `<object>` and `<embed>` documents (review P1, Electron calls them `object`) and agent tabs. It runs inside the existing per-session dispatcher in
   `egressGuard.ts`, after the agent egress check, because Electron keeps one `onBeforeRequest` listener per session.
   Requests that arrive while the dialog is open share its answer. Cancel is the default button. After Allow the agent
   egress check runs again, because the dialog can stay open for a long time.
7. **"One time".** The answer is stored in the same state file and forgotten once the app starts with a sandbox. A later loss
   asks again. Cancel holds for this run until the person presses Reload on a refused page or sends a tab that shows a page to
   another address, so a page or an agent that tries again cannot raise the dialog in a loop.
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

## Audits

- **Plan audit** (independent, Claude Opus 5.6 high): NO-GO with two P1s, both taken. The CA path was lost under
  `systemd-run --user`, and an external iframe on a local page passed the gate. Its P2s are in decisions 3, 6, 7, 9 and 10.
- **Code review** (independent, Claude Opus 5.6 high) of `007ba2879c`: NO-GO with one P1. Electron reports documents in
  `<object>` and `<embed>` as `object`, so they passed the gate. Fixed with its P2 (a load stopped before the answer marked the page
  that stayed) and its P3s. Round 2 of `e2bc703961`: GO, no P0, P1 or P2, two P3s listed under Open Gaps.

## Verification Proofs

Each new test was seen failing first, or failed to import before its module existed. Node 26.12.1, Linux x64.

Real Electron 45.7.0 under Xvfb, with the production modules and local servers standing in for external hosts:

| Step | Result |
|---|---|
| First external page, Cancel | one dialog, nothing served, tab shows the refusal |
| The page tries again, or a local page redirects out | refused, no second dialog |
| External iframe, `<object>` and `<embed>` on a local page after Cancel | not served, the local page stays |
| Person opens an address, Allow | dialog, page served, later external pages and frames served |
| Second start | no dialog |

The generated launcher with the same Electron, a real root-owned helper and a stub `unshare` that fails:

| Case | Result |
|---|---|
| Fresh archive | starts with `--no-sandbox`, `not_set_up`, command offered |
| After running that command | sandbox on |
| Helper replaced and version raised, as an update does | `lostInUpdate`, command offered |
| Root-owned helper on a `nosuid` mount | starts with `--no-sandbox`, `blocked`, no command (Chromium alone aborts there) |

`NODE_EXTRA_CA_CERTS` with a space in its path reached the app in all four.

Web entry closure (`check-entry-bundle.mjs`): 4,642,612 B to 4,642,579 B raw, 1,387,161 B to 1,387,194 B gzip. No budget changed.

Failing on the baseline too: three prepared-compile-cache tests and `split cross-build` in `scripts/release`.

## Open Gaps

- Review P3: when a local page prerenders another local page while an external load waits, Cancel still refuses the page, but the tab
  shows the plain blocked state without GOAT's explanation.
- Review P3: a tab closed while its page waits, followed by Allow, leaves one number in the gate's map until the app quits.
- NOT RUN: a packaged GOAT build, a real update through the updater under a systemd user session, Wayland, arm64.
- A person who uses GOAT only from another device cannot answer the dialog there. Pages wait until someone answers at the computer.
- An address typed into an empty tab after Cancel is refused without a new question. Its Reload button asks again.
- The updater cannot keep the root-owned helper, so the command is needed after each update on systems without user namespaces.

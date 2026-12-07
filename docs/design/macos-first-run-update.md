# macOS first run and desktop updates: Devin probe findings (lane MF, 2026-12-07)

A Devin probe on a fresh macOS VM (macOS 26.6.2 25G83 arm64) installed GOAT 2 Nightly 0.1.0-nightly.20261207.1, which
updated itself to .2 and then .3. This document checks each finding against the published artifacts and the source at
`64bde42aef` (`goat2`), records what is real, and plans the fixes. The rules it applies are in
[os-side-effects.md](./os-side-effects.md).

## Findings and verdicts

| # | Finding | Verdict | Evidence | Action |
|---|---|---|---|---|
| 1 | "... is damaged and can't be opened" for the DMG and for the app on the mounted DMG; the normal Gatekeeper prompt came later | Not reproduced from the artifacts | The published .1 and .3 DMGs (same SHA-256 as SHA256SUMS) on macOS 27.0: the DMG is Developer ID signed (team U9ATA49N28) with a stapled notarization ticket, `spctl -a -t open --context context:primary-signature` accepts it as "Notarized Developer ID"; the app on the read-only mount passes `codesign --verify --deep --strict`, `spctl -a -t exec` ("Notarized Developer ID"), `stapler validate` and `syspolicy_check distribution` ("ready for distribution"). No AppleDouble (`._*`) files; the only extended attributes are `com.apple.cs.*` (signatures codesign keeps in xattrs for 234 non-Mach-O files) and `com.apple.macl` on the two .app folders. | Record. The VM came from an org snapshot; "damaged" with a valid stapled signature points at that VM's Gatekeeper state (clock, assessment database, or a quarantine flag set by the download tool). Evidence that would refute this: `spctl -a -vv` or `syspolicy_check distribution` failing for the same file on a clean macOS 26 install. |
| 2 | .1 updated to .2 and .3 without a click on a first-run machine | Real | [auto-update.md](./auto-update.md) covers the host; the desktop app has its own updater. Its default policy `restart-when-idle` (`apps/desktop/src/updates/DesktopUpdates.ts` `scheduleRestartWhenIdle`) downloads on its own and quits and relaunches 60 s after the download when no thread runs. "Idle" counts running threads only, so a person clicking through first run, typing a first message or reading counts as idle. | Fix (S2). |
| 3 | Focus went to Finder at 21:51:34 and back at 21:51:37 during the update restart | Real (OS-FOCUS) | Quitting the frontmost app hands focus to Finder; the swap helper then relaunches with `open -n` (`applyVerifiedUpdate.ts` `SWAP_HELPER_SCRIPT`), which activates the new app, and the new window opens with `win.show()` + `win.focus()` (`main.ts` `reveal`). When GOAT was in the background, the relaunch takes focus from the app the person is using. | Fix (S2). |
| 4 | hc survived quit and update and kept running from the deleted `.GOAT 2 (Nightly).app.goat2-update-old-*` folder | Fixed by #4135 (`026f8a2d`) for new cores; none of .1, .2, .3 contains it | `git merge-base --is-ancestor 026f8a2d goat2-v0.1.0-nightly.20261207.{1,2,3}` is false for all three. The packaged app starts its host from `Contents/Resources/bin/goat2-host` (`main.ts` `hostBinary`) with `hc` beside it, so `paths::is_bundled_hc` is true and the host starts a stopped core from `<data_dir>/bin/hc`, which no app swap renames or deletes. A core that outlives quit is by design (it owns the terminals). A core started from the bundle by an older build is adopted and never stopped ([macos-tcc-external-volumes.md](./macos-tcc-external-volumes.md) decision 2: hc has no stop-if-idle, and checking `live` first races other clients); it moves to the stable copy at its next start. The swap helper deleting the old bundle under such a core is the R4 case that decision accepts. | Record. No desktop change. |
| 5 | The person chose Don't Allow, the permissions page says "Notifications: Granted" | Real | `apps/web/src/settings/PermissionsPage.tsx` reads the renderer's `Notification.permission`. In Electron that answer comes from the session's permission handler, never from macOS's notification authorization (UNUserNotificationCenter), so it says "granted" whatever the person chose. Electron 45 has no API for the macOS authorization status (`systemPreferences` covers camera, microphone and screen only). | Fix (S3): on macOS the page stops claiming a state it cannot read. Backlog: a native read. The UX lane (thread on macbookpro2) handed this item to this lane. |
| 6 | At first run "GOAT 2 Computer Use (Nightly) would like to receive keystrokes from any application." before computer use was used; computer use is on by default | Real trigger found | The helper's human-input watcher (`HumanInput.swift` `InputActivity.startTap`) always makes a listen-only event tap for pointer events; its comment says such a tap "needs no grant". Measured on this Mac (macOS 27.0) with a scratch app of its own bundle id: a listen-only `.cgSessionEventTap` for `mouseMoved`/`leftMouseDown` makes WindowServer ask tccd for `kTCCServiceListenEvent`, `universalAccessAuthWarn` takes it and the record becomes "Denied (System Set)" (the prompt). The same app polling `CGEventSource.secondsSinceLastEventType(.hidSystemState, keyDown/flagsChanged)` made tccd check ListenEvent but write no access record and call no prompt agent, and returned real ages without the grant. The watcher starts with every agent session's overlay (`main.swift` overlay channel), so the first computer-use session prompts for Input Monitoring, which GOAT's setup never asks for. The default (`HostSettings.computer_use_enabled = true`, `crates/goat2-contracts/src/settings.rs`) is recorded on #4146. | Fix (S1). |
| 7 | codex and grok "Not found on this Mac" | Skipped | Not reproducible without that VM. | None. |

## Slices

### S1: no Input Monitoring prompt from the human-input watcher (finding 6)

`InputActivity.start()` makes the event tap only when `CGPreflightListenEventAccess()` is true. Without the grant it
polls both kinds (pointer and keyboard), which the helper already does when a tap cannot be made, so a person's input
still pauses the agent; only the Esc emergency stop, which already needs the grant, stays off. The choice moves into a
pure `InputListening.plan(listenAccess:)` tested in `tests/HumanInputTests.swift` (red first against today's rule,
which plans a tap without the grant). The class comment and the OS-TCC row of os-side-effects.md say the tap needs
Input Monitoring.

The bundled cua-driver links `CGEventTapCreateForPid` and may ask during a session's own actions; that is inside an
agent tool call the person allowed (owner exception 2) and is not changed here.

### S2: automatic restarts wait for the person to be away, and never take focus (findings 2, 3)

- `DesktopUpdates` gets an optional `presence` port: `awaySeconds()`. An automatic install (policy origin,
  never one the person asked for) goes ahead only when the person has been away at least
  `AUTO_RESTART_AWAY_SECONDS` (300 s), checked when the install starts and again right before it quits. Otherwise it
  re-arms the existing idle timer and tries again later. A person's own "Restart to update" or "when work finishes"
  choice is unchanged. Without a port (tests, other callers) behaviour is today's.
- `main.ts` wires `awaySeconds` to Electron's `powerMonitor.getSystemIdleTime()` (combined session state, any input
  event). Same probe as S1: tccd checks ListenEvent, writes no access record and calls no prompt agent.
- Relaunch keeps the focus where it was. When the install starts, the backend records whether a GOAT window had focus.
  If none had, the swap helper relaunches with `open -n -g <app> --args --goat2-background-relaunch` and the new app
  shows its first window with `showInactive()` (os-side-effects OS-FOCUS). If GOAT had focus, relaunch is unchanged
  (`open -n`, window revealed): focus returns to GOAT, where it was. With S2's away rule the Finder interval of finding 3
  only happens while the person is away.
- Tests: `DesktopUpdates.test.ts` (automatic install waits while the person is present and goes ahead once away; a
  person's install ignores presence); `applyVerifiedUpdate.test.ts` end to end with the stub `open` (background:
  `-n -g <app> --args --goat2-background-relaunch`; foreground: `-n <app>` as today); a pure test of the argv flag.
  Red first: the presence test fails on today's code (it installs at once).

Windows and Linux relaunch paths are not changed (no focus model like macOS's here; Windows' helper is
`windowsUpdateInstaller.ts`).

### S3: the permissions page never claims a notification state it cannot read (finding 5)

On the macOS desktop app the Notifications row shows "Set in macOS settings" with its Open button instead of the
renderer's `Notification.permission`. Windows, Linux and the browser keep today's label. New key
`settings.permissions.notification.macos` in all nine catalogs. Backlog P2: read UNUserNotificationCenter's
`authorizationStatus` from a process with the app's bundle identity (a native module or a helper in
`Contents/MacOS`), expose it over IPC, then show granted, denied, not determined and provisional (the UX lane offered the
copy).

## Order and PRs

S1, S2 and S3 touch separate files and land as separate PRs: S1 (Swift helper + this document + os-side-effects row),
S2 (desktop updater), S3 (permissions page). Each gets its focused tests, `pnpm check:ratchets` and the fast CI.

## NOT RUN

- A clean macOS 26 install to retry finding 1.
- A signed helper build checked live for S1 (the scratch app measures the same API).
- A signed Nightly updated end to end on a person's Mac for S2 (the swap helper end-to-end test runs with a stub `open`).


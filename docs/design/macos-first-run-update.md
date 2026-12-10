# macOS first run and desktop updates: Devin probe findings (lane MF, 2026-12-07)

A Devin probe on a fresh macOS VM (macOS 26.6.2 25G83 arm64) installed GOAT 2 Nightly 0.1.0-nightly.20261207.1, which
updated itself to .2 and then .3. This document checks each finding against the published artifacts and the source at
`64bde42aef` (`goat2`), records what is real, and plans the fixes. The rules it applies are in
[os-side-effects.md](./os-side-effects.md).

The default observed in this probe was superseded by [the compatible desktop-update handoff](devlog/2026-12-10-live-desktop-update.md). A fresh profile now downloads updates for the next quit or an explicit UI restart.

## Findings and verdicts

| # | Finding | Verdict | Evidence | Action |
|---|---|---|---|---|
| 1 | "... is damaged and can't be opened" for the DMG and for the app on the mounted DMG; the normal Gatekeeper prompt came later | Cause unknown; no artifact or packaging defect found | The published .1 and .3 DMGs (same SHA-256 as SHA256SUMS) on macOS 27.0: the DMG is Developer ID signed (team U9ATA49N28) with a stapled notarization ticket, `spctl -a -t open --context context:primary-signature` accepts it as "Notarized Developer ID"; the app on the read-only mount passes `codesign --verify --deep --strict`, `spctl -a -t exec` ("Notarized Developer ID"), `stapler validate` and `syspolicy_check distribution` ("ready for distribution"). No AppleDouble (`._*`) files; the only extended attributes are `com.apple.cs.*` (signatures codesign keeps in xattrs for 234 non-Mach-O files) and `com.apple.macl` on the two .app folders. | Record. These checks ran on macOS 27.0 without the VM's quarantine flag, so they do not show what the VM's Gatekeeper saw. The VM came from an org snapshot, and "damaged" with a valid stapled signature fits a broken Gatekeeper state there (clock, assessment database, or the quarantine flag the download tool set), but that is unproven. Next evidence: on a clean macOS 26 install, the same bytes with the same quarantine flag, `spctl -a -vv`, `syspolicy_check distribution` and syspolicyd's log. |
| 2 | .1 updated to .2 and .3 without a click on a first-run machine | Real | [auto-update.md](./auto-update.md) covers the host; the desktop app has its own updater. Its default policy `restart-when-idle` (`apps/desktop/src/updates/DesktopUpdates.ts` `scheduleRestartWhenIdle`) downloads on its own and quits and relaunches 60 s after the download when no thread runs. "Idle" counts running threads only, so a person clicking through first run, typing a first message or reading counts as idle. | Fix (S2). |
| 3 | Focus went to Finder at 21:51:34 and back at 21:51:37 during the update restart | Real (OS-FOCUS) | Quitting the frontmost app hands focus to Finder; the swap helper then relaunches with `open -n` (`applyVerifiedUpdate.ts` `SWAP_HELPER_SCRIPT`), which activates the new app, and the new window opens with `win.show()` + `win.focus()` (`main.ts` `reveal`). When GOAT was in the background, the relaunch takes focus from the app the person is using. | Fix (S2). |
| 4 | hc survived quit and update and kept running from the deleted `.GOAT 2 (Nightly).app.goat2-update-old-*` folder | Fixed by #4135 (`026f8a2d`) for new cores; none of .1, .2, .3 contains it | `git merge-base --is-ancestor 026f8a2d goat2-v0.1.0-nightly.20261207.{1,2,3}` is false for all three. The packaged app starts its host from `Contents/Resources/bin/goat2-host` (`main.ts` `hostBinary`) with `hc` beside it, so `paths::is_bundled_hc` is true and the host starts a stopped core from `<data_dir>/bin/hc`, which no app swap renames or deletes. A core that outlives quit is by design (it owns the terminals). A core started from the bundle by an older build is adopted and never stopped ([macos-tcc-external-volumes.md](./macos-tcc-external-volumes.md) decision 2: hc has no stop-if-idle, and checking `live` first races other clients); it moves to the stable copy at its next start. The swap helper deleting the old bundle under such a core is the R4 case that decision accepts. Two cases still start a new core from the bundle and so meet the same deletion at the next update: a data dir off the startup disk (`paths::stable_hc` refuses it on purpose, see that document) and a failed copy (`service.rs` `stable_program` logs and keeps the bundled path). | Record. No desktop change in this lane; the two fallback cases join the hc-identity item in [docs/backlog/P2.md](../backlog/P2.md). |
| 5 | The person chose Don't Allow, the permissions page says "Notifications: Granted" | Real | `apps/web/src/settings/PermissionsPage.tsx` reads the renderer's `Notification.permission`. In Electron that answer comes from the session's permission handler, never from macOS's notification authorization (UNUserNotificationCenter), so it says "granted" whatever the person chose. Electron 45 has no API for the macOS authorization status (`systemPreferences` covers camera, microphone and screen only). | Fix (S3): on macOS the page stops claiming a state it cannot read. Backlog: a native read. The UX lane (thread on macbookpro2) handed this item to this lane. |
| 6 | At first run "GOAT 2 Computer Use (Nightly) would like to receive keystrokes from any application." before computer use was used; computer use is on by default | Real trigger found | The helper's human-input watcher (`HumanInput.swift` `InputActivity.startTap`) always makes a listen-only event tap for pointer events; its comment says such a tap "needs no grant". Measured on this Mac (macOS 27.0) with a scratch app of its own bundle id: a listen-only `.cgSessionEventTap` for `mouseMoved`/`leftMouseDown` makes WindowServer ask tccd for `kTCCServiceListenEvent`, `universalAccessAuthWarn` takes it and the record becomes "Denied (System Set)" (the prompt). The same app polling `CGEventSource.secondsSinceLastEventType(.hidSystemState, keyDown/flagsChanged)` made tccd check ListenEvent but write no access record and call no prompt agent, and returned real ages without the grant. The watcher starts with every agent session's overlay (`main.swift` overlay channel), so the first computer-use session prompts for Input Monitoring, which GOAT's setup never asks for. The default (`HostSettings.computer_use_enabled = true`, `crates/goat2-contracts/src/settings.rs`) is recorded on #4146. | Fix (S1). |
| 7 | codex and grok "Not found on this Mac" | Skipped | Not reproducible without that VM. | None. |

## Slices

### S1: no Input Monitoring prompt from the human-input watcher (finding 6)

`InputActivity.start()` makes the event tap only when `CGPreflightListenEventAccess()` is true. Without the grant it
polls both kinds (pointer and keyboard), which the helper already does when a tap cannot be made, so the helper still
reports a person's input; only the Esc emergency stop, which already needs the grant, stays off. The choice moves into a
pure `InputListening.plan(listenAccess:)` tested in `tests/HumanInputTests.swift` (red first against today's rule,
which plans a tap without the grant). The class comment and the OS-TCC row of os-side-effects.md say the tap needs
Input Monitoring.

What polling gives up (review rounds 1 and 2): polling cannot read the driver's event tag, and it keeps only each
kind's newest event per 25 ms. The host already lives with both on this path: the keyboard is polled today, the host's
own fallback monitor (`crates/goat2-host-cua/src/cua/human_input.rs`, a port of GOAT 1's polling path) polls both
kinds, and `cua::leases::ScreenPause` counts any input of the same kind inside an agent's call span as the agent's. So a
person's click that lands inside an agent's pointer call, or shares a poll with an agent's move, is not reported, where
the tap would have reported it. That is a precedent, not proof of equal sensitivity. Its weight today is small: the
engine pauses an agent for a person's input only while a desktop live-view takeover lease is held
(`engine.rs` `ORDINARY_INPUT_PAUSES = false`), and with Input Monitoring granted the tap and Esc work as before. Not
measured: physical and synthetic input interleaved on a signed helper without the grant.

The bundled cua-driver links `CGEventTapCreateForPid` and may ask during a session's own actions; that is inside an
agent tool call the person allowed (owner exception 2) and is not changed here.

### S2: automatic restarts wait for the person to be away, and never take focus (findings 2, 3)

- `DesktopUpdates` and the backend get an optional `presence` port, `awaySeconds()`. `main.ts` wires it to Electron's
  `powerMonitor.getSystemIdleTime()` (combined session state, any input event). Same probe as S1: tccd checks
  ListenEvent, writes no access record and calls no prompt agent.
- An automatic install (policy origin; never one the person asked for, including their "when work finishes" choice)
  goes ahead only when the person has been away at least `AUTO_RESTART_AWAY_SECONDS` (300 s). It is checked when
  `performInstall` starts and again in the backend right before the swap helper is handed the job: after the adapter's
  verification and the bundle's staging, the last point before anything irreversible (the helper spawn, then quit).
  The backend checks before staging in `installUpdate` and after staging through a `beforeHandoff` callback in
  `applyVerifiedUpdateInPlace`, which removes its staging folder when refused. On Windows the callback runs again after
  the helper reported ready (up to 30 s later) and ends that helper on a refusal: it was only waiting for the app to
  exit. The handoff check also requires the restart-when-idle policy and no running work (review round 2).
- A refusal is not an error. The updater port's `quitAndInstall({ automatic })` resolves `"deferred"`. `DesktopUpdates`
  then removes the install record, the backend clears its "quitting for update" flag, and the install re-arms through
  `scheduleRestartWhenIdle`: the policy origin is kept, running work defers as today, and otherwise the existing idle
  timer (60 s by default) tries again. A paused or install-on-quit policy, another download or dispose stops the retry
  through the checks that timer already makes, so there is no busy loop.
- An automatic install always relaunches in the background: the swap helper runs
  `open -n -g <app> --args --goat2-background-relaunch`, and the new app shows its first window with `showInactive()`
  (then maximizes it when it was maximized). The flag is one-shot: only the first window at startup reads it. An
  install the person started relaunches as today (`open -n`, window revealed and focused). With the away rule the
  Finder interval of finding 3 only happens while the person is away, and the new app never takes focus.
- Tests, red first where they apply: `DesktopUpdates.test.ts` (an automatic install waits while the person is present
  and goes ahead once away; a `"deferred"` answer re-arms without an error and without an install record; a switch to
  paused stops the retry; the person's own install ignores presence); `applyVerifiedUpdate.test.ts` end to end with the
  stub `open` (background `-n -g <app> --args --goat2-background-relaunch`, foreground `-n <app>`) and a refused
  `beforeHandoff` that spawns nothing and removes staging; a backend test that a person returning during staging gets
  no helper and no quit; a unit test of the one-shot flag.

Windows and Linux relaunch as before, in the foreground (Windows' helper is `windowsUpdateInstaller.ts`); the presence
checks apply on every platform, so there too an automatic restart only happens while the person is away.

### S3: the permissions page never claims a notification state it cannot read (finding 5)

The permissions page runs only in the desktop app (`permissionsAvailable` needs `goat2Desktop`), and on every OS there
the renderer's `Notification.permission` comes from Electron's session, not the OS. So on macOS, Windows and Linux the
Notifications row says "Set in your computer's notification settings" next to its Open button. New key
`settings.permissions.notification.system` in all nine catalogs; the four old status keys go. Backlog P2: read UNUserNotificationCenter's
`authorizationStatus` from a process with the app's bundle identity (a native module or a helper in
`Contents/MacOS`), expose it over IPC, then show granted, denied, not determined and provisional (the UX lane offered the
copy).

## Review

Terra (gpt-6.1-terra, xhigh) plan review round 1: CHANGES with three P1s. Moving the away check to just before the
helper handoff and relaunching every automatic install in the background are taken into S2. The third P1 (polling
cannot read the driver tag) is answered in S1 with the host's existing polling path. The P2s qualified verdicts 1 and 4
and tightened the re-arm rules; S3's label was accepted. Code review round 2: #4154 and #4160 APPROVE, #4157 CHANGES
with one P1 (Windows: the check ran before the helper's ready wait), fixed with the re-check after readiness; the P2s
(policy and work at the handoff, a Dock click cancels the background show, the polling limits above, S3 on every OS)
were taken.

## Order and PRs

S1, S2 and S3 touch separate files and land as separate PRs: S1 (Swift helper + this document + os-side-effects row),
S2 (desktop updater), S3 (permissions page). Each gets its focused tests, `pnpm check:ratchets` and the fast CI.

## NOT RUN

- A clean macOS 26 install to retry finding 1.
- A signed helper build checked live for S1 (the scratch app measures the same API).
- A signed Nightly updated end to end on a Mac for S2: LaunchServices' real `open -g`, `showInactive()` and a person
  returning mid-update (the swap helper end-to-end test runs with a stub `open`).
- A GOAT 1 comparison of the desktop restart rule: `origin/dev` was not reachable from this worktree.


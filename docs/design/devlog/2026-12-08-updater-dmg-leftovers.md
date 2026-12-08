# Updater disk image leftovers (UPD-DMG)

## Goal
Installing a desktop update leaves nothing behind: no "GOAT 2 (Nightly)" disk stays mounted (Finder sidebar,
/Volumes), no staging folder outlives its attempt, and the update cache holds one release instead of every one ever
downloaded. One install runs at a time, and quitting never cuts a staging short.

## Baseline & Audit Evidence
Baseline: goat2 at 2786d14097 (2026-12-08). Owner report and coordinator findings (reported, owner's Mac, goat2 at
0c8044ca30, Nightly 0.1.0-nightly.20261208.1):
- Nine browsable /Volumes mounts of one cached 20261206.3 dmg. Builds before 8d705b68e7d installed with
  shell.openPath(dmg) + quit, so every attempt mounted the dmg through DiskImages and nothing ejected it.
- A staging folder from 2026-12-07 with the 20261207.3 dmg still attached at mnt/ and a partial app in x/, created in
  the same minute a successful helper swap ran: a second staging ran and the process exited mid-staging. The old
  sweep then could never delete the folder (rm over a mounted read-only volume fails, the error was swallowed).
- updates/cache held 5 dmgs (1.8 GB); nothing pruned it.

Inferred from reading code at the baseline:
- After a handoff, ElectronUpdaterAdapter.quitAndInstall clears installInFlight and DesktopUpdates.performInstall
  clears its action while the app is still quitting (host stop, up to 2 s browser close), so an idle-timer, work
  subscription or person install could stage again (apps/desktop/src/updates/ElectronUpdaterAdapter.ts quitAndInstall,
  apps/desktop/src/updates/DesktopUpdates.ts performInstall finally).
- main.ts will-quit skipped installOnQuit whenever quittingForUpdate was set, which onBeforeQuitAndInstall sets before
  staging starts, then called app.exit(0): a quit during an automatic or person-started staging exited with the dmg
  attached inside the staging folder.
- Downloads are never reused after a restart (a restored offer downloads again), so every finished artifact older than
  the one in use is dead weight.

GOAT 1 (origin/dev 98ff572b9c): the install action stays held from admission until the process exits on success; only
an interrupt (resetInstallAction) or failure (recoverFailedInstall) releases it
(apps/desktop/src/updates/DesktopUpdates.ts:608-745), and before-quit returns "installing" instead of starting a
second install (apps/desktop/src/app/DesktopLifecycle.ts:175). v1 has no own cache or mount cleanup: it installs
through electron-updater, which keeps its downloads in its own cache folder.

## Decisions
- One install at a time (lane, after v1): desktopUpdateBackend latches the handoff; a later install request joins it
  (no staging, the app is asked to quit again). installOnQuit waits for a staging in flight (at most
  QUIT_WAITS_FOR_STAGING_MS, 3 min) and counts a handed-off install as done; will-quit always calls it.
- Detach only what is ours (owner scope): images whose image-path is in updates/cache, or mounted inside the updates
  folder; detach the image's whole disk (/dev/diskN, which also takes an APFS image's synthesized container), plain
  then -force. A staging folder whose image will not detach, or whose mounts hdiutil cannot list, is never removed.
- Staging folders are claimed in memory before they exist (claimStagingDir), so neither the install-time sweep
  (folders over an hour old) nor the startup sweep (any age) touches one this process is filling.
- Cache: after a finished download only that artifact stays (plus one handed to a waiting helper, which the Windows
  installer still reads after exit); at startup every finished artifact goes except the one waiting to install, and
  partial downloads older than 2 days go (younger ones resume).
- Review round 1 (Terra, xhigh) P1: on Windows the helper can still wait for the old app's host while a person starts
  GOAT again, and that new process would prune the setup.exe the helper is about to run. After a handoff whose
  installer reads the cached file after exit (windows-installer, OS-opened installers), the backend writes
  updates/handed-off-update.json (a list of {file, helperPid, at}); every prune keeps that file while the helper pid lives (24 h
  without a pid) and drops the record afterwards. P2: staging claims and mount checks compare real paths too
  (/var vs /private/var).
- Review round 2 P1: one record was overwritten by a second, overlapping handoff (a GOAT started while the first
  helper waited hands a newer setup.exe to a second helper). The record now lists every handoff whose helper may still
  run; a write keeps the live ones, a read drops the ended ones. No third review round (AGENTS.md: at most two); the
  fix has its own red-first test (overlapping handoffs keep both setup files).
- New code lives in apps/desktop/src/updates/updateLeftovers.ts (loaded lazily, so startup does not load it) and
  apps/desktop/src/updates/updateCache.ts.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix_updater_dmg_leftovers | UPD-DMG lane | apps/desktop/src/updates, main.ts will-quit | see PR (2026-12-08) |

## Verification Proofs
On the branch, before the fix (red): 8 new tests failed (staging sweep detach x2, second install after handoff,
quit during staging, cache after download, startup sweep x3). After the fix (2026-12-08, macOS 27):
- node --test src/updates/*.test.ts src/startupImportGraph.test.ts (apps/desktop) -> 197 pass, 0 fail.
- pnpm test (apps/desktop) -> 1182 pass, 0 fail.
- pnpm -r typecheck -> exit 0; pnpm check:ratchets -> exit 0; node scripts/check-discipline.ts -> 0 findings.
- Real macOS run in a scratch updates folder under the lane scratch dir (real hdiutil, the live data dir untouched):
  an APFS update dmg attached inside a staging folder over an hour old was detached and the folder removed by the
  install-time sweep; through the backend's startup sweep, a cache dmg mounted in /Volumes and one mounted in a fresh
  orphaned staging folder were ejected, the folder removed, old artifacts and a stale partial pruned, a fresh partial
  kept, and a dmg outside the cache stayed mounted (detached by hand afterwards); diskutil showed no leftover volume.
- Round 1 fixes: the Windows test (helper alive -> a second backend on the same data folder keeps setup.exe) and the
  path alias test failed on d8dafb52d0 and pass after; updates tests 201 pass after round 2, desktop pnpm test 1186 pass,
  typecheck and ratchets exit 0.
- Pre-existing race fixed in the same file: the macOS end-to-end helper test read the stub open log while the stub was
  still appending (1 failure in 3 full runs); the stub now writes a temp file and renames it in.
NOT RUN: a packaged Nightly install end to end (needs a signed release on the feed); Windows and Linux real runs
(the sweep runs no hdiutil there; covered by the Linux unit test only).

## Open Gaps
- The owner's Mac still holds updates/staging-fkDPc8 (63 MB) and the 5 cached dmgs until a build with this fix starts.
- before-quit still skips the running-work question while an automatic install is in flight (isQuittingForUpdate is
  set before staging); automatic installs only start with no running work, so this was left as is.

# Windows desktop self-update: leftover update folder blocks every later update (#4262)

## Goal
A rolled-back or interrupted Windows update never leaves a folder that stops the next one, and when the installer
does refuse (exit 6 or 8), Settings › Updates and the fleet Update dialog say why and name the folder.

## Baseline & Audit Evidence
Baseline `6a58c05b5` (origin/goat2, 2026-12-07).

- Reported (issue #4262): GOAT 2 Nightly .3 did not update to .4 on a Windows 11 machine; `setup.exe /S` exited 6 twice;
  a `GOAT 2 (Nightly).update-old` folder (1 entry) sat beside the install; moving it aside let `/S` exit 0.
- Observed (read-only probe of the moved-aside backup on that machine): the 1 entry is `resources\\` holding
  `engine-helper` (75 files) and `forge-helper` (8 files), no marker and no `Uninstall.exe`; none of those paths exist
  in the new install; longest path 140 characters (no MAX_PATH issue).
- Inferred from `scripts/release/package-platform-release.ts` at the baseline: after a successful swap the old
  folder was emptied by its own uninstaller (which deletes the marker and only the files of its inventory), then the
  script deleted the marker again and ran a non-recursive `RMDir`. Files no inventory listed (left by earlier in-place
  installs) kept the folder alive without a marker, and every later run stopped at exit 6. The existing model test
  "keeps files it does not know beside the install, and the next update stops (exit 6)" encoded exactly this.
- Inferred: the helper (`apps/desktop/src/updates/windowsUpdateInstaller.ts`) logged the exit code only; the
  restarted app never showed it.
- Observed: NSIS `RMDir /r` recurses into junctions (NSIS `Source/exehead/util.c` myDelete checks only
  `FILE_ATTRIBUTE_DIRECTORY`), so it is not used.

## Decisions
- The marker holds text (`goat2-update-folder/1`) and is compared case-sensitively (StrCmpS); an empty marker
  (first swap installer, or a run stopped before the text was written) also counts as ours. Any other text: not ours.
- A marked folder is removed whole by `goat2_remove_tree` (NSIS function): every path is asked for its attributes
  (`GetFileAttributesW` through the bundled System plugin); a reparse point, or a path whose attributes cannot be read,
  is only removed as a link (RMDir/Delete) and never opened, even when that removal fails (review R1 P1: inferring
  "real folder" from a failed RMDir would follow an undeletable junction). The marker is deleted only after a scan
  finds nothing else left; if the folder still exists afterwards, the marker is written again (review R1 P2).
- The old version's uninstaller is no longer run on the folder beside the install (it deleted the marker and the
  uninstall entry); the uninstall section keeps its owner check for downgrades to older installers.
- Desktop: before quitting, refuse with `updateWindowsLeftover` (folder path) when a folder beside the install exists
  that the installer would refuse. After a failed run the helper writes `install-helper-result.json` (exit code and
  the folder the installer's message names); the restarted app shows it (`lastInstallFailure`) until the next install.
- Folders without our marker are never touched (unchanged rule).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_4262_win_update_leftover` | #4262 lane | NSIS script, helper, desktop state, Settings and Update dialog | code tip `6e469289a`, READY for the coordinator (gh pr create refused on the lane VM) (2026-12-07) |

## Verification Proofs
- Review R1 (gpt-6.1-terra xhigh, on `98cac3359`): CHANGES, P1 junction followed when its RMDir fails, P2 marker
  deleted before a failing RMDir. Both fixed; the 3 new model tests fail on `98cac3359` and pass after.
- Windows run 1 on `98cac3359` (scratch probe install): did not reach PASS 0; the harness imported
  package-platform-release.ts, which needs `@electron/fuses` (no node_modules in the scratch checkout). The harness and
  the model test now import `windows-nsis-script.ts` (node built-ins only). Desktop updater tests there: 20/20 pass.
- Review R2 (same reviewer, on `69978ca20`): APPROVE; P2 (scan through a top-level link that cannot be removed)
  fixed in `6e469289a` with a red-first model test.
- Windows runs 2 and 3 (Windows 11, Node 22.22.0, NSIS 3.10, probe app only): `windows-update-e2e.ts` PASS
  0,1,2,3,4,6,7,8,5 exit 0 on `69978ca20` and on `6e469289a`; model tests 25/25 and desktop tests 20/20 there; probe
  key, folders and processes gone afterwards.
- `pnpm check:ratchets` exit 0 (after moving the NSIS builder and the new updater tests to their own files);
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings; web unit tests for updates/settings/desktop 590 pass.
- NOT RUN: Windows arm64; an update from the currently shipped Nightly installer to this one.
- `node --test scripts/release/windows-nsis-update.test.ts`: new model (marker text, links, locked files, kills); the
  #4262 cases fail on the baseline script (9 of 20 red) and pass with the change.
- Desktop unit tests (`windowsUpdateInstaller.test.ts`, `DesktopUpdates.test.ts`) and web screen tests
  (`AboutSettingsPage.test.tsx`, `UpdateEverythingDialog.desktopApp.test.tsx`, `desktopUpdates.test.ts`): the 4 new
  web tests fail without the UI change.
- `pnpm -r typecheck` exit 0; `node scripts/check-web-i18n.ts` 0 problems; `python3 scripts/v1-lift.py --check` 0 problems.

## Open Gaps
- Machines that already hold an unmarked leftover from the first swap installer still get exit 6 (by design: not
  ours); the desktop now names the folder before quitting so the person can move it.

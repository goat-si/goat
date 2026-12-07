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
- A marked folder is removed whole by `goat2_remove_tree` (NSIS function): every entry first gets a plain `RMDir`,
  which removes a link or an empty folder as it is; only a real folder still there is opened. The marker is deleted
  last; anything left (a file in use) gets the marker written again, so the next run removes it.
- The old version's uninstaller is no longer run on the folder beside the install (it deleted the marker and the
  uninstall entry); the uninstall section keeps its owner check for downgrades to older installers.
- Desktop: before quitting, refuse with `updateWindowsLeftover` (folder path) when a folder beside the install exists
  that the installer would refuse. After a failed run the helper writes `install-helper-result.json` (exit code and
  the folder the installer's message names); the restarted app shows it (`lastInstallFailure`) until the next install.
- Folders without our marker are never touched (unchanged rule).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_4262_win_update_leftover` | #4262 lane | NSIS script, helper, desktop state, Settings and Update dialog | in progress (2026-12-07) |

## Verification Proofs
- `node --test scripts/release/windows-nsis-update.test.ts`: new model (marker text, links, locked files, kills); the
  #4262 cases fail on the baseline script (9 of 20 red) and pass with the change.
- Desktop unit tests (`windowsUpdateInstaller.test.ts`, `DesktopUpdates.test.ts`) and web screen tests
  (`AboutSettingsPage.test.tsx`, `UpdateEverythingDialog.desktopApp.test.tsx`, `desktopUpdates.test.ts`): the 4 new
  web tests fail without the UI change.
- `pnpm -r typecheck` exit 0; `node scripts/check-web-i18n.ts` 0 problems; `python3 scripts/v1-lift.py --check` 0 problems.

## Open Gaps
- Machines that already hold an unmarked leftover from the first swap installer still get exit 6 (by design: not
  ours); the desktop now names the folder before quitting so the person can move it.

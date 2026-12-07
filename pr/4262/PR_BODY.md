## Summary

On Windows, one interrupted or rolled-back desktop update could leave `GOAT 2 (Nightly).update-old` beside the install folder without the installer's marker. Every later `setup.exe /S` then stopped at exit 6 and nobody was told (#4262). After this change, the installer removes its own leftovers whatever they hold, and an update that still cannot install says why in Settings › Updates and in the Update dialog, naming the folder.

**How the leftover came about.** The user's leftover held 83 files under `resources\engine-helper` and `resources\forge-helper` that no uninstaller inventory listed; earlier in-place installs had left them. After a successful swap, the old version's uninstaller deleted the marker together with the files it knew. The script then deleted the marker again before a non-recursive `RMDir`, so the unknown files kept the folder alive, unmarked.

**Installer** (`scripts/release/windows-nsis-script.ts`, split out of `package-platform-release.ts` for the 1000-line ratchet, which re-exports it):
- The marker now holds text (`goat2-update-folder/1`, compared case-sensitively). An empty marker also counts as ours: the first swap installer wrote one, and so does a run stopped before the text was written. A file of that name with any other text is not ours, and such folders are never touched.
- A marked folder is removed whole by a small NSIS function. Every path is first asked for its attributes (`GetFileAttributesW`). A junction, symbolic link or unreadable path is only removed as a link and never opened, even when that removal fails, so nothing a link points to is ever deleted. NSIS's own `RMDir /r` follows junctions, so it is not used.
- The marker is deleted last, only after a scan finds nothing else left. A file still in use keeps the folder marked, and the next run removes it.
- The old version's uninstaller is no longer run on the folder beside the install. The exit 6 message names the folder.

**Desktop updater** (`apps/desktop/src/updates/windowsUpdateInstaller.ts`):
- Before GOAT quits, the update is refused with the folder's path when a folder the installer would refuse sits beside the install, so GOAT stays open and says so.
- After a failed installer run, the helper writes `install-helper-result.json` (exit code, and the folder the installer's message names for exits 6, 7 and 8) before it starts the previous version. The restarted app shows it as `lastInstallFailure` until the next install attempt.

**UI:** Settings › About › Updates and the desktop row of the fleet Update dialog show the installer's reason as an alert line. The new strings are in all 9 locales.

| Settings › Updates | Update dialog |
|---|---|
| ![settings-updates.png](https://raw.githubusercontent.com/goat-si/goat/0683f688aa88be65f229b1e9402c7eb417eead91/pr/4262/settings-updates.png) | ![update-dialog.png](https://raw.githubusercontent.com/goat-si/goat/0683f688aa88be65f229b1e9402c7eb417eead91/pr/4262/update-dialog.png) |

Machines that already hold an unmarked leftover from the first swap installer still get exit 6, because that folder is not provably ours. They now see the folder's path before GOAT quits, so the person can move it.

Windows preflight (`fp preflight --runtime node --operation exit-code|encoding --target powershell`) ranks redirected-ps-output-mojibake, bom-less-ps1-cp949 and detached-powershell-exits-success-without-command. The result crosses as a UTF-8 file written by `[IO.File]::WriteAllText` and read with BOM stripping, never through redirected stdout. The helper script keeps its UTF-8 BOM, and the detached start keeps its ready-marker handshake.

Closes #4262

## Verification

- `node --test scripts/release/*.test.ts`: 0 failures. `windows-nsis-update.test.ts` (25 tests) models the emitted NSIS, including functions, `FindFirst`, links, marker text, locked files and killed runs. Red-first: the #4262 cases fail on the baseline script, and the review-fix cases fail on the commits before them.
- Desktop: `node --test src/updates/*.test.ts src/*.test.ts`: 311 pass, 0 fail (new: `windowsUpdateInstaller.test.ts` folder inspection, pre-quit refusal, result parsing and helper ordering; `DesktopUpdates.installFailure.test.ts`).
- Web: `vitest run --project unit src/v1/seam/goat2/updates src/settings src/desktop AboutSettingsScreen.test.tsx`: 76 files, 590 tests pass. New screen-level tests (`AboutSettingsPage.test.tsx`, `UpdateEverythingDialog.desktopApp.test.tsx`, `desktopUpdates.test.ts`) fail without the UI change.
- Real Windows (Windows 11, Node 22.22.0, NSIS 3.10), using a probe app in its own scratch folder and registry key, never the live install: `node scripts/release/windows-update-e2e.ts --makensis …` prints PASS 0,1,2,3,4,6,7,8,5 and exits 0 on 6e469289a (the code tip; the head 0c02f465e adds only the devlog entry). New cases: unknown files leave no folder; a marked leftover with a junction inside is removed and the junction's target kept; an unmarked folder is refused before quitting, the installer exits 6, and the helper records the folder. Probe key, folders and processes are gone afterwards.
- `pnpm -r typecheck` exit 0; `pnpm check:ratchets` exit 0; `node scripts/check-web-i18n.ts` 0 problems; `python3 scripts/v1-lift.py --check` 0 problems; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- Review: gpt-6.1-terra xhigh, run locally before the PR. R1 returned CHANGES (P1: a junction whose `RMDir` fails would be opened; P2: marker deleted before a failing `RMDir`), both fixed. R2 returned APPROVE, and its P2 (scan through an unremovable top-level link) is fixed in 6e469289a with a red-first test.
- NOT RUN: Windows arm64; an update from the currently shipped Nightly installer to this one (same NSIS code paths are covered by the model and the probe e2e).

## Checklist

- [x] Scope stays focused and avoids unrelated cleanup.
- [x] Focused regression tests were added or updated for behavior changes.
- [x] Docs or provenance notes were updated when needed (devlog `docs/design/devlog/2026-12-07-windows-update-leftover.md`).
- [x] Security-sensitive changes (release installer) were explicitly reviewed.
- [x] Contributor attribution: not applicable.


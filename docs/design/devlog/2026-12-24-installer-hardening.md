# Installer hardening and phone pairing instructions

## Goal

- Uninstalling GOAT 2 on Windows deletes nothing while a program still uses its files, works where PowerShell is
  restricted, and keeps entries another copy of GOAT uses.
- Setup refuses a Windows version or processor it cannot run on, and says so when a first install cannot be unpacked.
- A healthy Start Menu shortcut survives updates, and pins that point into an update folder are repaired.
- Linux packages unpacked as root belong to root.
- The phone names the same desktop page, section and button the desktop shows, in all nine languages (#5638).

## Baseline & Audit Evidence

Base `b27963d2f4` (2026-12-24, includes #7247). Work class C4 (release packaging, uninstall, files on disk).

Observed with makensis 3.09 and Wine 11.23 on Linux, on the script this base generates and a small stage whose three
programs only sleep:

| # | Case | Observed |
|---|---|---|
| 1 | Uninstall, nothing running, no working PowerShell | exit 9, nothing removed. Every retry ends the same way |
| 2 | Uninstall while only `resources\\bin\\goat2-pen.exe` runs and the close helper reports success | exit 9 after the app, the host and `app.asar` are already deleted |

Observed on the published `goat2-v0.1.0-nightly.20261224.2` Linux archives: every entry belongs to uid 997, gid 973, the
build runner's ids. Unpacked with sudo, another local account with that uid can change the app.

Read from code:

| # | Finding | Where |
|---|---|---|
| 3 | The uninstaller's close helper knows two programs. The updater knows ten that can outlive the app | `scripts/release/windows-nsis-script.ts:61`, `apps/desktop/src/updates/windowsHelperScript.ts` `Stop-OwnedInstallSidecars` |
| 4 | The app gets a fixed 1.5 s to close, then it is ended | `windows-nsis-script.ts:77` |
| 5 | Fixed file names in %TEMP%, the same for Nightly and stable, one of them a script that is run | `windows-nsis-script.ts:193` |
| 6 | Two setups, or a setup and an uninstall, of one channel can run at once | no lock in the script |
| 7 | The login item, toast activator and app ID entries are removed without checking which exe they name. Only the URL scheme is checked | `goat2_un_owner` |
| 8 | Every update rewrites the Start Menu shortcut, which drops the app ID and activator until the app starts again | `registryLines` |
| 9 | Links made while GOAT ran from `<default>.update-old` (exit 7) keep pointing there | none repaired |
| 10 | `replaceAll("$", "$$")` inserts one dollar sign, so `$` in a path is not escaped | `escapeNsisString` |
| 11 | `Electron.lnk` stays when a person updates and uninstalls without starting the new version | known limit of #7247 |
| 12 | Interactive setup over a running GOAT unpacks everything, waits 10 s, then only says that GOAT is running | `goat2_update` |
| 13 | An uninstall while the update helper waits for GOAT to quit is undone: the helper installs GOAT again | helper accepts an empty InstallLocation |
| 14 | A first install does not check whether unpacking worked: it registers GOAT and exits 0 | `goat2_fresh` |
| 15 | Setup checks neither the Windows version nor the processor. The arm64 package installs on x64 and cannot start | no check in the script |

Checked, no defect: the Windows PowerShell 5.1 `.Count` on a single process (every count is taken on `@(...)`). Not
applicable: per-machine (HKLM) installs and file associations. No GOAT 2 installer writes either, and no AppImage ships.

Download page (#5638, #5606, #5584): its source is not in this repository. The live page (read 2026-12-24) names Settings ›
Machines and Pair a device, chooses the APK by the browser's CPU type with a link to every APK, and links to the release
list when GitHub does not answer. No version is fixed in the page or its script. The part of #5638 that still reproduces here
is the Android text: German names a page "Geräte" that does not exist, and German, Spanish, French, Korean and Russian name
sections or buttons with other words than the desktop.

## Decisions

An independent plan review (claude-opus-5-6, high) found no P0 and three P1. Its corrections are part of this list.

1. Close helper: a GOAT process is one running from the full path of a program this installer installed. The list is built
   from the packaged files, so a new helper is covered without a second list. The app is asked to close and gets up to 8 s,
   the rest 3 s. What is left is ended through its process handle. Other programs in a folder chosen with /D= stay.
2. Before the first delete the uninstaller opens every installed file: DELETE access for all, write access too for exe, dll
   and node files, which Windows refuses while one runs. Only error 32 or 33 means "in use", so a read-only file never
   blocks. Held files are retried for up to 10 s in all, then exit 9 with the install untouched. Deletes are retried too.
   PowerShell only helps: this check decides.
3. Helper files are in $PLUGINSDIR, a new folder for each run that NSIS removes.
4. One mutex per channel and Windows user (`Global\<app id>.setup.<user>`). With a window the second run stops at once. A
   silent run waits up to 60 s, then stops when the registered version or folder changed meanwhile, so an update never
   brings back a GOAT that was just uninstalled. Both are exit 11. Where Windows refuses the mutex, setup goes on without it.
5. The update helper does not start GOAT after exit 11 and installs nothing when GOAT was uninstalled while it waited. The
   app explains exit 11 in all nine languages.
6. The scheme, app ID, activator and login item go only when their program is inside this install folder or an update folder
   beside it. That is judged on long paths before any file is deleted. A scheme with a command that names no path stays.
7. The Start Menu shortcut is written only when it is missing or names another target. Uninstall keeps it when its target
   still exists, and removes `Electron.lnk` when it names this exe.
8. The app repairs Start Menu, taskbar, Start and desktop links that name its exe in `.update-old` or `.update-new`.
9. Setup with a window asks before it closes a running GOAT, before it unpacks or recovers anything. Cancel is exit 10.
   Silent runs still never close GOAT.
10. A first install that cannot be unpacked removes what it wrote, registers nothing and exits 3.
11. Exit 12: Windows older than 10 (Electron's floor), or a processor the package does not run on. The x64 package stays
    allowed on Windows 11 on Arm, which runs it. A value that cannot be read never stops an install.
12. Linux archives belong to 0/0, and the release verifier refuses any other owner.
13. Android, iOS and web pairing texts use the desktop's own labels. A test compares all nine languages.

## Verification Proofs

Linux, Node 26.12.1, makensis 3.09, Wine 11.23. The new behaviour tests failed on the base script first.

| Command | Result |
|---|---|
| `node --test scripts/release/windows-*.test.ts` with `GOAT2_NSIS_WINE` | 0 fail, 1 skipped (Windows only); the Wine file 6 of 6 in six runs |
| `node --test scripts/release/*.test.ts` | 1 fail: it needs a default Rust toolchain, which that machine lacks |
| Desktop `node --test "src/**/*.test.ts"` | 3 fail in `compileCache.test.ts`, the same 3 on the base commit |
| `pnpm -r typecheck`, ratchets, web i18n, frontend layers, surface parity | pass |

The Wine run covers: uninstall without PowerShell, exit 9 with every file in place while one helper runs, the shortcut kept
byte for byte or rewritten, entries of another copy kept, and a failed first install (exit 3). By hand under Wine: the
question setup asks while GOAT runs, Cancel (exit 10), and the arm64 package on x64 (exit 12). By hand with PowerShell 7.5 on
Linux: the close helper finds exactly one leftover process, ends GOAT's programs and leaves others in the same folder.
Android: `:app:testPreviewDebugUnitTest` for `Beta29LocalizationTest` (8) and `FirstConnectionFaceTest` (39) pass.

The independent code review (claude-opus-5-6, high) passed with no P0 or P1. Fixed from it: a URL scheme registered to
something else could be deleted (P2), the folder was not read again after the wait for the lock, Abort skipped the cleanup
of a failed first install, and one icon path was cut wrong for names with `İ` (P3).

NOT RUN:

- Anything on real Windows, including the close helper under Windows PowerShell 5.1, x64 on Arm and a signed build
- `scripts/release/windows-update-e2e.ts` (Windows only). It does not typecheck on the base commit either: it lacks
  `goPath`
- The opt-in `ci:*` jobs

## Open Gaps

- P2: run `windows-uninstall-close.test.ts` and one install, update and uninstall on Windows before the next release.
- P3: the macOS server archive is still written with the build account's ids. Its installer unpacks with
  `--no-same-owner`.
- P3: update helpers already installed start GOAT after exit 11. The 60 s wait makes that rare.
- P3: no workflow runs the Wine tests. A Linux job with makensis and Wine would.
- P3: a DMG audit found no defect in the packaging script. It was read, not run.

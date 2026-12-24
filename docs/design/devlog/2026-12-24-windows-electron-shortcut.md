# Windows: no Electron.lnk in the Start Menu (#7235)

Base: `6e566d5b856`. Branch: `fix/7235-windows-electron-lnk-aumid`.

## Cause

`scripts/release/package-platform-release.ts` renamed `electron.exe` to `<display name>.exe` but left the resources inside it
alone, so the shipped exe still had ProductName and FileDescription "Electron" and Electron's icon.

Electron 45.7.0 creates its notification presenter on first use. `Notification.isSupported()` is enough; no toast has to
appear. Creating it runs `NotificationActivator::RegisterActivator()`, whose `EnsureShortcut()`
(`shell/browser/notifications/win/windows_toast_activator.cc`) writes `<ProductName>.lnk` into the user's Start Menu with the
process AppUserModelID. The name comes from `GetApplicationName()` (`shell/common/application_info_win.cc`), which reads the exe's
version resource. `app.setName()` is not used there. That is why the shortcut came back after it was deleted.

## Fix

- `apps/desktop/scripts/windows-exe-identity.ts` stamps the version strings and `assets/goat2/goat2-windows.ico` into the exe
  before the fuses and before signing. The packager reads them back and fails on a difference.
- `inspectWindowsStagedAppDir` (release verifier) refuses an installed app whose exe has another name.
- Each channel has a fixed toast activator CLSID. Electron now looks at the installer's own shortcut, and the installer
  rewrites that shortcut on every update. With a random CLSID each update would leave another key under
  `HKCU\Software\Classes\CLSID`. The startup sync writes AppUserModelID and CLSID together, so Electron finds the shortcut
  valid and does not rewrite it. The uninstaller deletes the channel's key.
- `apps/desktop/src/notifications/windowsStartMenu.ts` deletes `Electron.lnk` at startup only when its target is this exe and
  its AppUserModelID is this channel's. `mainReady.ts` loads it with `import()`, so the boot chunk stays in its budget
  (194.6 KiB, base 195.0 KiB).

## Channels

| Channel | AppUserModelID | Start Menu shortcut |
|---|---|---|
| Stable | `si.goat.goat2` | `GOAT 2.lnk` |
| Nightly | `si.goat.goat2.nightly` | `GOAT 2 (Nightly).lnk` |
| Dev | `si.goat.goat2.dev` | none: no Windows Dev package exists |

An unpackaged Dev run uses the stock `electron.exe` from `node_modules`, which is shared and must not be edited. Electron still
writes `Electron.lnk` while that run is open; the app deletes it on quit, or at the next start after a crash.

## Proof on Windows 11

A probe with its own name and AppUserModelID ran the production functions in Electron 45.7.0:

| Case | Result |
|---|---|
| Exe as packaged before | `Notification.isSupported()` creates `Electron.lnk` |
| Same install, stamped exe | leftover removed, installer shortcut stamped, its bytes unchanged after the presenter starts |
| Installer rewrites the shortcut | same CLSID, no new registry key |
| Installer shortcut missing | Electron writes it under the app's name |
| Another app's `Electron.lnk` | unchanged |
| Unpackaged run | `Electron.lnk` removed on quit |

`Get-StartApps` resolved the probe's AppUserModelID to its display name. The user agent did not change.

## Known limits

- The random CLSID keys that earlier builds registered under `HKCU\Software\Classes\CLSID` stay. They point at the app's exe.
- Someone who updates and then uninstalls without ever starting the new version keeps `Electron.lnk`: only the app removes it.

## Review

An independent review found one P0: `verify-binary-format.ts` imported `resedit` statically, but the release `assemble` job loads that
file without node_modules. It is now imported where it is used; `scripts/release/assemble-import.test.ts` covers it.

## NOT RUN

- A complete installer built with makensis, installed and updated on a machine.
- Windows on Arm.
- Seeing the toast banner: Electron reported it shown, but the screen capture did not contain it.

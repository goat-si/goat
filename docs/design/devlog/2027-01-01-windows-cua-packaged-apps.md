# Windows computer use: packaged apps, frame windows and the apps the owner allows

Status: in progress. Live proof on a Windows PC is outstanding.

## Problem

Calculator could not be driven. Binding its window worked, and the first read was refused as `outside_manifest`.
Launching a package id without its `!App` part opened File Explorer.

## Root cause (measured on Windows, driver 0.87.0-goat.1)

- The driver does return an id for the Calculator window, and it is the shared host's:
  `C:\Windows\System32\ApplicationFrameHost.exe`. It lists no row for the running `CalculatorApp` process.
- GOAT never admits that host as an app, so the window had no manifest grant.
- Windows names the app: the frame's child window (`Windows.UI.Core.CoreWindow`) belongs to `CalculatorApp`, whose
  Application User Model ID is `Microsoft.WindowsCalculator_8wekyb3d8bbwe!App`.
- Binding with that id answered `target_missing`, and with `shell:appsFolder\<id>` `invalid_argument`.
- While the window is minimized the child window leaves the frame, so the frame names no app until it is restored.

## Owner decisions (2027-01-01)

- On Windows, computer use may control password managers, Windows Security, credential dialogs, Registry Editor, Task
  Manager and Windows Settings, also from the owner's linked machines. macOS and Linux are unchanged.
- GOAT itself stays excluded. Password redaction stays on. Nothing works around UAC or UIPI.

## Design

- `windows_hosted.rs` identifies a frame window by the process inside it: the child windows of that one handle, and the
  Application User Model ID Windows attests for their process. The `list_apps` row of the frame host is not used,
  because one process owns the windows of many apps.
- Only `{pid, window_id}` of the bound window enters the driver manifest (`resources.desktop.windows`). The frame host's
  executable is never admitted, so its other windows stay out of reach.
- When Windows names no app, the approval key is `pid <pid> window <id>`. It is never stored as Always allow.
- Every bound call checks that the window still shows the same app, because Windows reuses window handles.
- `shell:appsFolder\<id>` is read as a packaged app id. A package id without `!App` is looked up in the installed apps and
  launched by its full id. Two apps in one package are refused as `target_ambiguous`.
- `is_excluded_application` decides what may be controlled. `is_sensitive_application` keeps notifications, recordings and
  the metadata of overlapping windows protected for apps that may now be controlled.

## Still refused on Windows

- `consent.exe`, `credwiz.exe` and `runas.exe`: the pinned driver 0.87.0-goat.1 answers `hard_denied_app` to a manifest
  that names one of them and does not start, so admitting one would stop computer use for every app.
- The lock screen, `mmc.exe`, Control Panel and other admin tools the owner did not name.
- Any window that runs as administrator: binding it answers `elevated_window_restricted`.

## Evidence

- `cargo test -p goat2-host-cua` on Windows: 666 passed, 5 failed. The same 5 fail on base `aee688e6c9e`: two in
  `open_file`, `a_disk_image_path_is_refused_before_launch`, `driver_launch_forwards_isolated_sessions_...` and
  `manifest_hot_reload_is_version_gated_...`.
- Before the privacy split, the existing notification, window stack and recording tests failed on Windows. They pass now.
- The pinned driver 0.87.0-goat.1 starts with a manifest that grants one `{pid, window_id}`, and with manifests that name
  `regedit.exe`, `Taskmgr.exe`, `CredentialUIBroker.exe` or `SystemSettings.exe`.

## NOT RUN

- The live proof with this build.
- `check-ratchets` on the lane machine: its Python does not start in isolated mode.

# Windows computer use: packaged apps, frame windows and the apps the owner allows

Status: implemented and proven on a Windows PC. The pull request holds the live result of its final head.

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
- Windows reuses window handles, so `driver/calls.rs` checks every driver call against the app the window was bound as,
  right before it is sent and after the wait for a window that does not respond. Window reads are checked again after
  the answer. The window comes from the call itself, from its `target` and from its steps. Waits and live previews also
  check the app their own conversation was approved for.
- A frame window's grant ends when the window closes or shows another app. A minimized app keeps its grant, and calls to
  it are refused until it is restored.
- Reads, input reports and recovery hints for a frame window never name the frame host's other windows.
- Remote calls match the program a path ends in, so an allowed name in a folder does not open a blocked program.
- `shell:appsFolder\<id>` is read as a packaged app id. A package id without `!App` is looked up in the installed apps and
  launched by its full id. Two apps in one package are refused as `target_ambiguous`.
- `is_excluded_application` decides what may be controlled. `is_sensitive_application` keeps notifications, recordings and
  the metadata of overlapping windows protected for apps that may now be controlled.

## Still refused on Windows

- The lock screen, `mmc.exe`, Control Panel and other admin tools the owner did not name.
- Any window that runs as administrator: binding it answers `elevated_window_restricted`.

`consent.exe`, `credwiz.exe` and `runas.exe` were refused here with driver 0.87.0-goat.1, which does not start with a
manifest that names one of them. Since 0.87.0-goat.2 (#8303) they are allowed on Windows. They stay sensitive, so their
notifications, recordings and window metadata remain hidden.

## Evidence

- `cargo test -p goat2-host-cua` on Windows with a private temporary folder, after merging Batch #26: 674 passed, 3 failed,
  6 ignored. The same 3 fail on base `aee688e6c9`: two in `open_file` and `a_disk_image_path_is_refused_before_launch`.
- `cargo clippy -p goat2-host-cua --all-targets -- -D warnings`, `cargo fmt --check`, `cargo check -p goat2-host --tests`,
  `check-discipline` and `check-ratchets` pass.
- Before the privacy split, the existing notification, window stack and recording tests failed on Windows. They pass now.
- The pinned driver 0.87.0-goat.1 starts with a manifest that grants one `{pid, window_id}`, and with manifests that name
  `regedit.exe`, `Taskmgr.exe`, `CredentialUIBroker.exe` or `SystemSettings.exe`.

Live on a second Windows PC, with the engine of this branch and the installed driver 0.87.0-goat.1:

| Check | Build | Result |
|---|---|---|
| Calculator 1 + 2 = | `9ec8b44c14`, `24e6d02f25` | read back as 3 |
| Notepad launched without `!App` | `9ec8b44c14` | Notepad opened, no File Explorer window |
| Photos | `9ec8b44c14` | opened and read |
| Settings | `24e6d02f25` | Home, System and Personalization through the left list, no setting changed |
| Calculator and Settings open together | `24e6d02f25` | each click changed only its own app |
| Wrong pid and window pair, old binding of a minimized or closed window | `24e6d02f25` | refused |
| All of the above, Photos and Notepad | `4206d8e6dd` | pass. A restored Calculator worked again on its old binding |
| Windows Security | `9ec8b44c14` | opened, only its frame and title were read |
| Task Manager, Registry Editor | `9ec8b44c14` | opened as administrator, and Windows blocks reading them |

Independent review:

- Round 1 and 2 failed earlier heads on calls that skipped the binding check, on remote path matching and on identity
  checks in bind and launch.
- Round 3 failed `150d237aba`: the shared check did not read the window in an input's `target`, and a preview could show an
  app that another conversation had bound in the same window. Both are fixed, and the first has a test that fails without
  the fix.
- Round 4 failed `4206d8e6dd`: the check ran before a wait of up to 2 seconds for a window that does not respond. It runs
  after that wait now. Input reports also name only the window they are about.

- Round 5 passed `3836aed4b4`. Batch #25 (#8270) then changed the same driver call path. A read of a window that went to
  another app is refused before the private-window record of #8270 notes it. The pull request holds the review and live
  result of the merged head.

## Known limits

- With driver 0.87.0-goat.1 a key sent to Calculator in the background did not arrive. 0.87.0-goat.2 changes that route.
  The pull request holds the live result.

## NOT RUN

- Password managers and credential dialogs on a live desktop.
- A live call from another linked machine. Unit tests cover the remote app list.

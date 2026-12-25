# iOS Build 33, lane 9: start a thread in a folder, and find that folder

Branch `goat2_ios_b33_l9_folder_browser_and_start_fix` off `009d00126f`. Only `apps/mobile-ios` and this file change.
`Localizable.xcstrings`, `GoatAppDestinations.swift`, `phone_policy.rs` and `apps/mobile/` are untouched.

## 1. The bug

Reported by the owner on 2026-12-25: Choose project > Folder path with `~/developer/new/700_projects/cli-jaw` was refused on Send with
`no project goat2-folder:~/developer/new/700_projects/cli-jaw`.

A draft in a folder has an ID of the app's own, `goat2-folder:<path>`. The app removed it from `start_thread` only for `goat2-folder:~`.
The host itself expands `~` in `cwd` when it makes a thread (`home_path.rs`, since 2026-12-04), so only the ID was refused. The app still
asks for the full path of `~/x`, so a missing folder is noticed before the thread starts.

| Way to start | Before | Now |
|---|---|---|
| New thread, and another computer of the fleet | the ID as `projectId` | `cwd` only |
| No project | `cwd: "~"` | neither field |
| `~/x` | sent as written | full path from `browse_directory` |
| Another computer of the fleet, `~/x` | the ID as `projectId` | `cwd: "~/x"`, expanded by that computer |
| Queued offline, by this or an earlier build | the ID as `projectId` | corrected when it is delivered |
| Work locally | the ID as `projectId` | `cwd` only |

The rule is in `NewTask/LiveGoatCoreClient+StartFolder.swift`.

## 2. The folder browser

`NewTaskFolderBrowserSheet` replaces the alert. It opens in the home folder of the computer. A name in the field filters the open folder, a
path lists what the computer has there, and Start here opens the folder once more before it is accepted.

Decisions:

- The answer uses the names on disk. `~/developer` works on a Mac although the folder is `Developer`, and threads are grouped by path.
- The host shows folders to a phone only over their own connection (`phone_policy.rs`, `BrowseDirectory` with a `machine`). For a computer
  reached through another one the sheet says so and takes a full path, which is checked when the thread starts.
- The texts are in `NewTaskFolderBrowserL10n.swift`. Besides the nine requested languages it has Russian, which the app offers. The app has
  no Traditional Chinese setting yet, so that text appears only for a locale that asks for it.
- `LiveProjectFolderBrowsingClient` now passes on the host's reason. Add project and Settings use the same client.

Known limits:

- The host answers a folder it may not read with an empty list (`browse.rs`), so the sheet cannot tell it from an empty folder.
- The host lists at most 1,000 folders. One beyond that is not suggested, but its full path can be typed.

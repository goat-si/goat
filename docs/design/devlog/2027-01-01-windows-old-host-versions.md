# Old host versions on Windows are removed again (2027-01-01)

A Windows install kept every host version it ever had: 62 folders and 46.7 GB on one PC. macOS and Linux keep the newest three
and every one still named. The reason for the exception was that a scheduled task may name a version and could not be read.
The task starts through the junction in `current` since #4300, and the uninstaller reads the tasks already.

## What an update does now

After it succeeded, `collect_versions` (`crates/goat2-host-service/src/update/run.rs`) keeps on Windows too:

- the newest three,
- the target of every junction in `current`, and every version a `.cmd` in `bin` names,
- the version before this update, the new one, and every version a GOAT task names.

If one of these cannot be read, nothing is removed and the log says why.

## Why a folder goes in steps

Measured on Windows: a running program does not stop its folder from being renamed, and `remove_dir_all` deletes the files
beside it before it fails. Opening a file alone for writing does fail while a program runs or reads it. So
`update/old_versions.rs`

1. opens every file of the folder alone for writing, one after the other,
2. reads the junctions and launchers again and renames the folder to `.removing.<version>`,
3. looks at every file again, and gives the name back when one is in use,
4. renames it to `.deleting.<version>` and deletes it. Links are removed, never followed.

A stopped cleanup goes on with the next update: `.removing.` goes through step 3 again, `.deleting.` may miss files already and
never gets its name back. When a name cannot be given back, the cleanup stops and removes nothing more. Old `.update.*` and
`.kept-*` folders go the same way, since the staged host runs from one for its version.

## Proof on Windows

- `gc_on_windows_removes_whole_folders_and_none_in_use` with a real running program: started directly, through a junction that
  moved on, and between the first look and the rename, a service pointed at the folder in between, and a cleanup stopped in both
  states. It fails without the second look, without the second reading of the junctions, and with a plain delete.
- The built `goat2-host update` on a throwaway prefix with 12 copies of a real version and a real signed archive. Three old hosts
  ran from three of them, one of those already renamed: all three answered `/health` before and after, with 55 of 55 files each.
  The next update, with the hosts stopped, removed them.
- Two GOAT tasks of the PC were read in 0.3 to 0.5 s. Deleting one version folder took about 50 ms.

## Known limits

- While a file is looked at, nobody else can open it. A program that starts from an old version nobody names any more can fail at
  that moment.
- A read-only file, or one this account may not write, keeps its folder. The log names the file with every update.
- A task this account cannot see is not read. A program it runs still keeps its folder.
- The installer's own `.i-*` folders stay.

NOT RUN: the installed GOAT. Its disk use is measured before and after the first Nightly with this change. macOS and Linux keep their
behaviour, and only CI runs it.

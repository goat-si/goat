# Old host versions on Windows are removed again (2027-01-01)

A Windows install kept every host version it ever had: 62 folders and 46.7 GB on one PC. macOS and Linux keep the newest three
and every one still named. The reason for the exception was that a scheduled task may name a version and could not be read.
The task starts through the junction in `current` since #4300, and the uninstaller reads the tasks already.

## The rule

After an update succeeded, `collect_versions` (`crates/goat2-host-service/src/update/run.rs`) keeps on Windows the newest three,
the version before, the new one, and every version that is named. A version is named when its folder name stands anywhere, in any
letter case, in

- a GOAT task,
- a file in `bin`,
- the real path in which a link in `current` ends.

That keeps one too many rather than one too few. When one of these cannot be read, leads nowhere, or names a version by a short
name or a variable, nothing is removed and the log says why. At most ten folders go with one update, the oldest first.

## Why a folder goes in steps

Measured on Windows: a running program does not stop its folder from being renamed, and `remove_dir_all` deletes the files
beside it before it fails. Opening a file alone for writing does fail while a program runs or reads it. So
`update/old_versions.rs`

1. opens every file of the folder alone for writing, one after the other,
2. renames the folder to `.removing.<version>`,
3. reads the names again and looks at every file again, and gives the name back when it is named or in use,
4. renames it to `.deleting.<version>` and deletes it. Links are removed, never followed.

A stopped cleanup goes on with the next update: `.removing.` goes through step 3 again, `.deleting.` may miss files already and
never gets its name back. When the version was installed again meanwhile, its older copy waits until nothing uses it. Old
`.update.*` and `.kept-*` folders go the same way, since the staged host runs from one for its version.

## The lock

Everything that points a launcher or a service at a version holds the prefix lock (`update.lock`) while it does. New are
`goat2-host service install`, with its way back to the version before, and `install-goat2-server.ps1`. Both wait up to 60 s for a
running update and then say so. The order is the prefix first and the lock of the data folder second, as an update takes them.
The installer gives the lock back before it calls the service command.

## Proof on Windows

- `update/old_versions_tests.rs` with real running programs, `an_install_waits_for_an_update_of_its_prefix`, and the installer test
  `a_host_only_install_has_no_goat2_launcher`. Each fails when its part is taken out: the second look, the names after the rename,
  letter case, a junction behind a junction, UTF-16, a version installed again, the limit of ten, and either lock.
- The built `goat2-host update` on a throwaway prefix with 18 copies of a real version and a signed archive. Three old hosts ran
  from three of them, one of those already renamed: all three answered `/health` before and after, with 55 of 55 files each.
  Exactly ten others went. The next update, with the hosts stopped, removed the rest.
- Read only on a PC with 61 versions: its two tasks, launchers and junction pass the rule and name one version.

## Left out

Keeping every version that was active in the last seven days: on a Nightly PC those were 12 folders, about 9 GB instead of 2.

## Known limits

- While a file is looked at, nobody else can open it. A program that starts from an old version nobody names any more can fail at
  that moment.
- A read-only file, or one this account may not write, keeps its folder. The log names the file with every update.
- Two accounts that share one install: the tasks of the other account cannot be seen. A task through `current` is safe, since its
  junction is read. One that names a version folder itself, as before #4300, is safe only while its program runs.
- An installer script from before this change takes no lock.
- A script in a version folder that a foreign Node or PowerShell runs is not seen as in use. GOAT starts none: the Node helpers in
  the archive are empty stand-ins for retired ones.
- The installer's own `.i-*` folders stay when it was stopped.

NOT RUN: the installed GOAT. Its disk use is measured before and after the first Nightly with this change. macOS and Linux keep their
behaviour, and only CI runs it.

# goat2 on the PATH after installing the desktop app (Windows and Linux)

## Goal

- After GOAT 2 is installed on Windows, `goat2` works in a new terminal (cmd, PowerShell, Git Bash).
- After GOAT 2 starts once on Linux, `~/.local/bin/goat2` runs the desktop app's own CLI.
- Installing again and updating change nothing that is already right. An uninstall takes away only this install's entry.
- A `goat2` that GOAT did not make is never replaced, and no other PATH entry is ever changed.

## Baseline & Audit Evidence

Base `ad85f5ca06` (2026-12-24, includes #7265 and #7273). Work class C4 (installer, user environment, files on disk).

| # | Finding | Where |
|---|---|---|
| 1 | macOS links `goat2`, `goat2-host`, `goat2-pen` and `goat2-pen-rust` into `~/.local/bin` at app start, with a lock, a channel order (Dev < Nightly < Release) and no replacing of files or of live links into anything but a GOAT 2 app. A dangling link is replaced whatever it names | `apps/desktop/src/cliShim.ts` |
| 2 | Linux only inspects and logs, Windows does nothing | `cliShim.ts` `syncCliShimsAtStartup` |
| 3 | The Windows setup writes no PATH entry. The CLI is in `resources\bin\goat2.exe` | `scripts/release/windows-nsis-script.ts` |
| 4 | `resources\bin` also holds `goat2-host.exe`, `goat2-pen.exe`, `hc.exe` and `onnxruntime.dll`. Connecting to a machine over SSH takes the first `goat2-host` and `goat2-pen` on PATH as its installed server, so that folder on PATH would register the app's private host as a service, which then blocks every update | `crates/goat2-host-service/src/ssh/host_prepare_windows.rs:50`, `ssh/host_prepare/remote.rs:94` |
| 5 | Linux ships one tar.gz per channel. No deb, AppImage or desktop uninstaller exists | `scripts/release/package-platform-release.ts` |
| 6 | The server installer stops when `~/.local/bin/goat2` is not its own link, and so does `goat2-host update`. A desktop link there would make a server install fail that works today | `scripts/install-goat2-server.sh` `check_launcher`, `crates/goat2-host-service/src/update/publish.rs` |
| 7 | `goat2 uninstall` skips a launcher that leads outside its versions folder | `crates/goat2-host-service/src/uninstall/install.rs` |
| 8 | `goat2 doctor` has two commands (`--reindex-threads`, `--storage`) and neither reads the launcher or PATH | `crates/goat2-host-cli/src/cli/args/history.rs` |
| 9 | The classic NSIS way (ReadRegStr, WriteRegStr) cuts a PATH at 1024 characters | NSIS_MAX_STRLEN |

## Decisions

An independent plan audit (claude-opus-5-6, high) found no P0 and one P1 (a link to an app unpacked in /tmp, whose path
another account can take over once the folder is gone). Its corrections are part of this list.

### Windows

1. The package gets a folder `resources\cli` with two small launchers: `goat2.cmd` (cmd, PowerShell) and `goat2` (sh, for Git
   Bash). Both start `..\bin\goat2.exe`. A hard link or copy of goat2.exe there would not find `goat2-host.exe` beside itself.
   The files are part of the staged tree, so updates and the uninstall list cover them. The verifier asks for both.
2. Only a finished install or update adds `$INSTDIR\resources\cli` to `HKCU\Environment` `Path`, at the end. It goes before the
   entry of the folder GOAT was installed in before, and Release goes before Nightly. An entry that is there never moves.
3. The value is read and written through advapi32 in memory sized from the value, never as an NSIS string:
   - Its type is kept (REG_EXPAND_SZ when there is none) and %VARS% stay as they are.
   - Nothing changes on a read error, another type, an odd length, data behind the first terminator, a result over 32,766
     characters, or an install folder with a semicolon.
   - An entry counts as ours in any letter case, in quotes, with a closing backslash, with %VARS% or in 8.3 form.
   - One mutex per Windows user covers every channel. Type and bytes are read again right before the write, and the edit
     starts over when they changed (five times at most). A very short window against other programs stays.
   - WM_SETTINGCHANGE is sent only after a change, with 1 s per window, and hung windows are skipped.
4. The uninstaller removes its entry once every file is known to be free and before it deletes them, because only an existing
   folder has a long name to compare. Exit 9 for a running program keeps the entry. This also holds for a copy that is no
   longer the registered one. After exit 7 the entry names the folder GOAT could not go back to: the next setup repairs
   that, and an uninstall from the update folder removes it.
5. PATH problems never fail a setup or an uninstall.

### Linux

6. At app start an unpacked release folder links only `goat2` (finding 4), with the lock and rules macOS has. The channel of a
   live link is read from the app folder it leads into. The other three names are only inspected, as before. A dangling
   link is repaired only when it names a desktop app (`.../resources/bin/goat2`).
7. No link is made when another account can write to the app's bin folder or any folder above it, sticky folders and
   folders of a shared group included.
   An AppImage mount and a developer run only inspect.
8. `install-goat2-server.sh` and `goat2-host update` may replace a `goat2` link that leads into a desktop app or names one that is
   gone. Every other foreign launcher still stops them. The app leaves the server's link alone and links again after the
   server is uninstalled.
9. `goat2 uninstall` removes the `goat2` link of the desktop app it was started from, and one whose app is gone. A link into
   another live app stays, and the preview says whose it is. This does not depend on who else uses the server's install.
   It also removes the server of the data folder, as before, so
   the user guide tells people to delete the app folder and the link.

`goat2 doctor` needed no change: it reads neither the launcher nor the PATH.

## Verification Proofs

Linux x64, Node 26.15.1, makensis 3.09, Wine 12.0-rc2. The new tests failed first: 5 of the Wine cases on the old setup, the
Linux app cases, the server installer script and 3 Rust tests.

| Command | Result |
|---|---|
| `node --test scripts/release/windows-nsis-real.test.ts` with `GOAT2_NSIS_WINE` | 16 pass, 0 fail |
| `node --test "scripts/release/*.test.ts"` | 359 pass, 1 fail (needs a default Rust toolchain, also noted for #7265) |
| `node --test` on the NSIS hardening and update models | 59 pass |
| `apps/desktop` `cliShim.test.ts` | 24 pass |
| Desktop `node --test "src/**/*.test.ts"`, before the review fixes | 2622 pass, 3 fail in `compileCache.test.ts`, which #7265 lists on its base too |
| `cargo test -p goat2-host-service --lib` | 847 pass, 1 ignored |
| `cargo test -p goat2-host --test uninstall_keepalive` | 6 pass |
| `cargo clippy -p goat2-host-service --all-targets -- -D warnings` | pass |
| `scripts/test-install-goat2-server.sh` | pass |
| `pnpm -r typecheck`, ratchets, surface parity, discipline | pass |
| actionlint 1.7.12 on both release workflows | only notes on lines this change does not touch |

The Wine run covers a PATH of more than 2,000 characters, both text types, no PATH at all, a full PATH, damaged values, every
spelling of the entry with an 8.3 name, a new install folder, both channels, a PATH another program changes before the
write, and a second channel that waits. Taking out the lock, the compare or the register restore made exactly the test for it fail.

By hand with the real `goat2` and `goat2-host` in a scratch home: the app's start made the link, `goat2 --version` and both
`goat2 doctor` commands ran through it (`--storage` asks for a running host, as before), `goat2 uninstall --dry-run` changed
nothing, `--yes` took the link away, and the server's `goat2 uninstall` kept the link of a live app and removed a dead one.

The independent code review (claude-opus-5-6, high) passed with no P0 or P1. Its two P2 and five P3 are fixed.

NOT RUN:

- Anything on real Windows, including PowerShell, Git Bash and Windows on Arm
- The two release workflows
- A packaged Linux app with a window: its start step ran from the source with a release folder layout
- The opt-in `ci:*` jobs

## Open Gaps

- P2: nothing here ran on real Windows. The release jobs now check the user PATH and both launchers around their real
  install and uninstall, so the first release build is that proof.
- P2: a GOAT version without this change that sets up a server over SSH on a Linux computer with the desktop app stops with
  "another launcher is already at ...". It sends its own older installer. Removing `~/.local/bin/goat2` or updating the
  connecting computer solves it.
- P3: `goat2.cmd` has the limits every .cmd launcher has, the server's included: text is cut at a line break, and
  PowerShell passes `&` on unquoted. A small native launcher would remove both.
- P3: a `goat2` command that runs for a long time blocks an update like any program of the app (exit 4). That was so before,
  but the command is now easier to reach.
- P3: an older setup run over this version knows nothing of the entry, so its uninstaller leaves it behind.
- P3: a server update that crashed while `goat2` was absent removes whatever is at that name when it recovers
  (`update/activation.rs` `restore_launchers`). The app links again at its next start. Older than this change.

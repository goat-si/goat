# Provider CLI install, PATH and `goat2 doctor`

## Goal
Installing, updating or repairing a provider CLI from GOAT works wherever the same command works in a
terminal, and `goat2 doctor` tells a person what is wrong with this machine and what to do about it.
Class C3 (host-kit, engine-api, host-engines, host-diagnostics, host-cli, host main).

## Baseline & Audit Evidence
Baseline `b27963d2f4` (2026-12-24). PR #7250 (landed as a959804146, merged in here) keeps the installer's output tail and
relaxes `$ErrorActionPreference` around `npm prefix -g`. This work does not repeat either.

| # | Root cause | Where (baseline) | Source |
|---|---|---|---|
| R1 | An update of a Codex found through its npm shim asks npm for a verbatim prefix (`\\?\C:\...`): the check resolves `codex.cmd` to the native exe in `node_modules`, and `fs::canonicalize` returns that spelling | `install_recipes_windows.rs:314-321`, `windows_program.rs:355-358` | observed: npm 10.9.11, 11.17.0 and 12.2.3 end every install into such a prefix with 'Maximum call stack size exceeded', exit 1; the plain spelling works |
| R2 | An npm that was stopped leaves `.<name>-<8 characters>` beside the package. npm derives that name from the path, so every later install fails with ENOTEMPTY. GOAT's own cancel and timeout stop npm that way | `install_recipes.rs:257-268` | observed: npm 10.9.9 exits 217 on Linux and npm 10.9.4 exits 190 on macOS until the folder is gone |
| R3 | `[ -w "$prefix/lib" ]` misses a root-owned `lib/node_modules` or `bin` (left by one npm run with sudo), so npm fails with EACCES where `~/.local` would have worked | `install_recipes.rs:266-268` | inferred from code |
| R4 | AppImage variables (`LD_LIBRARY_PATH`, `PYTHONHOME`, `ARGV0`, ... under `$APPDIR`) reach installers and CLIs. Only the ACP registry's sign-in hash drops them | `env_scrub.rs:149-163`, `auth_state.rs:41-86` | inferred from code |
| R5 | A Windows PowerShell child inherits PowerShell 7's `PSModulePath`, and its own cmdlets then fail to load | `install_recipes.rs:829-864` | observed: `Get-FileHash` is gone (CommandNotFoundException), which vendor scripts check downloads with |
| R6 | The host's PATH is fixed at start. Node installed afterwards is not found, though the failure says "Install Node.js, then Install again" | `install_recipes_windows.rs:182-186` | observed: npm.cmd is not found until the registry's PATH is added |
| R7 | A headless host appends only `~/.local/bin`, `~/.bun/bin`, Homebrew and `/usr/local/bin`, and it removes fnm's per-shell folders without adding fnm's stable one. An fnm user has no `node` or `npm` at all | `shell_environment.rs` `merge`, `append_cli` | inferred from code |
| R8 | nvm without `NVM_SYMLINK_CURRENT` has no fixed folder, so a login shell that times out loses node and npm | `cliPath.ts:59`, `append_cli` | inferred from code |
| R9 | Install runs the installer again over a CLI that works, when the last check is old | `auth.rs:809-828` | inferred from code |

## Decisions
1. **One list of CLI folders**, `goat2_engine_api::cli_dirs`: fixed user folders, the version managers' variables
   (`NVM_DIR`, `FNM_DIR`, `VOLTA_HOME`, `PNPM_HOME`, `BUN_INSTALL`, `N_PREFIX`, `ASDF_DATA_DIR`, `MISE_DATA_DIR`, `CARGO_HOME`), nvm's
   default version read from its alias files, and Homebrew. It is pure over injected lookups. Users: the host's PATH at
   start, the installer's PATH, the search after an install, and the doctor. Folders are added after the person's PATH
   and never reorder it.
2. **AppImage variables**: `goat2_engine_api::process::app_image_env_edits` drops `ARGV0` and `OWD`, and removes only entries under
   `$APPDIR` from a fixed list of path variables. What the person set stays. The host applies it to itself before any thread
   starts and keeps `APPDIR`/`APPIMAGE`, which `pen_node.rs` reads. `scrub_host_runtime_env` applies it to a child and drops those two as well.
   It does nothing unless `APPDIR` is set.
3. **npm leftovers**: on macOS and Linux only after npm failed, and only a leftover of an install GOAT stopped or one older than ten minutes, because an npm
   running in a terminal keeps its rollback copy there. The copy that works is found by starting the program with `--version`: a
   `package.json` or a link in `bin` is there for a half-made copy too. When the leftover is the one that works it is put back, and linked again
   before the retry. The other copy is moved aside and deleted only once this one starts. Windows keeps no time for a moved folder, so there the
   write time of the folder around it is read before npm starts. Also on Windows, leftovers beside a copy that starts go before npm runs, whatever
   their age: over one whose program still runs, npm 11.17.0 ended with EBUSY and mixed files of two versions.
   An install GOAT ends is asked first (SIGTERM, five seconds), so npm can roll back by itself. When it did, nothing is marked as stopped.
4. **Prefix choice**: npm's own prefix only when `lib/node_modules` and `bin` are writable too, else `~/.local`.
5. **Windows**: the plain spelling of the prefix, no inherited `PSModulePath` for a PowerShell child, and before an install and after
   it the folders the registry's PATH gained since the host started are appended to the host's own PATH (Windows only, where changing the
   environment is thread safe).
6. **Before a first install**: when PATH holds a program by the CLI's name, GOAT checks the provider again and skips the installer only when
   that check finds it installed and answering with its version. Update and repair always run the installer, and refuse with the owner's own command for a copy that Homebrew,
   Bun, pnpm, Volta, Scoop, winget or Chocolatey installed.
7. **Failure sentences** for causes that have a fix: the CLI is in use (EBUSY, EPERM, ETXTBSY), node is missing for npm,
   scripts blocked by policy. GOAT never works around a machine's PowerShell policy.
8. **`goat2 doctor`** with no flag runs every check read-only and works with the host stopped. Each check has an id, a status (ok, warn, fail,
   skipped), one sentence and a fix. `--json` prints the same. Exit 0 without a failure, else 1. The existing `--storage` and
   `--reindex-threads` stay as they are.
   - Host: data folder, owner and access, lock against record against process against `/health`, leftover record, version against this CLI, free space.
   - Databases: size, WAL size, header, access, and with GOAT stopped `quick_check` of each one up to 512 MB, opened so that SQLite writes nothing.
   - Providers: every copy found, the one GOAT starts, version, shadowed or broken copies, sign-in and version as the running host sees them,
     and a CLI this terminal finds but the host does not.
   - Machine: node and npm as GOAT's installers find them, npm prefix access, npm leftovers, the install lock folder, curl and bash, the temporary folder,
     AppImage variables, and on Windows PowerShell policy and a PATH older than the registry's.
9. No line is added to `goat2-host-core`.
10. **Install locks**: npm installs share the machine's npm lock. A vendor's own installer and updater take one lock per program
   (`~/.cache/goat2/locks/cli-<program>.lock`), in the host and in the fleet updater. When the lock folder cannot be written, npm installs
   end with a sentence that names it and a vendor's installer runs without the lock.

### Surfaces
| Surface | Change |
|---|---|
| `goat2-engine-api` | new `cli_dirs.rs`, `process/app_image_env.rs`, `windows_path.rs`; `env_scrub.rs` calls the second |
| `goat2-host-kit` `shell_environment.rs` | the shared folder list; a desktop-prepared environment gets it too |
| `goat2-host` `main.rs` | cleans its own environment first |
| `goat2-host-engines` `providers/` | scripts, prefix, search, preflight, failure sentences; new `cli_scan.rs` for the doctor |
| `goat2-host-diagnostics` | new `doctor/`: report types, data folder and database checks |
| `goat2-host-cli` | `doctor` with no flag, its host, provider and machine checks, human and JSON output |
| Wire contracts, clients, web | none |

### Checks
Each root cause gets a test that fails on the baseline. Affected crates: `cargo test` and `cargo clippy --all-targets -- -D warnings` for
`goat2-engine-api`, `-host-kit`, `-host-engines`, `-host-diagnostics`, `-host-cli`, and `goat2-host`; `cargo fmt --check`; ratchets, parity, layers, discipline.
Windows: the same unit tests on a Windows machine, and an update of a scratch copy through the real script.

## Reviews
Plan audit (independent, before the code): no P0, six P1, all taken into the decisions above.

| Finding | Now |
|---|---|
| Clearing leftovers before the install can delete a live npm's rollback copy | decision 3 |
| Skipping the installer on a weak check can report success for a broken CLI | decision 6 |
| New PATH folders change the ACP registry's sign-in digest | `cli_dirs::without_added` leaves out what GOAT added |
| Updating a copy another package manager owns runs npm | `install_support.rs` `manager_command` |
| The npm recipe lacks `--include=optional` and `--allow-scripts` | `npm_flags` |
| The Windows fallback prefix is never on the host's PATH | `cli_dirs::windows_dirs` |

Code review of `0414c0d766` (independent): no P0, one P1, eight P2, all fixed.

| Finding | Fix |
|---|---|
| P1: a lock folder that cannot be made stops vendor installs that worked before | decision 10 |
| A `package.json` was taken as proof of a working copy | decision 3, found again with real npm: its rollback also restores the link |
| Grok's `agent` link reported as a Cursor that does not start | `binary_identity::answer_of` tells another program from no answer |
| Registry PATH folder and another account's SID shown by the doctor | the home folder is `~`, the account is left out |
| A doctor probe could wait on a child's open output | the first line is enough |
| Exit 127 of a vendor script blamed Node.js | npm recipes only |
| 'Waiting for another install' stayed up during the install | the first message is sent again |
| Last access times on Windows | decision 3 |

Code review, round 2, of `25dd66f5a8`: approved, no P0 or P1, two P2 and eleven P3, all fixed in the commit after it.

| Finding | Fix |
|---|---|
| P2: a cancel during recovery ended the version check too, so a good copy read as broken and was deleted | the script stops before every change once it was asked to end |
| P2: the mark of a stopped install stayed after npm had rolled back, so the next install skipped the age check | the mark goes when the installer ended without being killed |
| Two leftovers: the second replaced the good one just put back | it stops after one was put back and linked |
| The doctor read a provider still being checked as installed, and failed for a broken copy GOAT does not use | it needs a version or a path, and warns |
| `$LASTEXITCODE` of an earlier program could pass for a working copy | reset before the check |
| The verbatim path rule looked at the program's path, not the prefix | the prefix is converted, for shims too |
| `LD_PRELOAD` may be separated by spaces | both separators |
| Claude Code's second update try without its proxy ran without the lock | it takes the lock |
| The first-install check's own result was not used for the repair | read again |
| 'Shell profile' on Windows, tests that started real CLIs or asked a real port | neutral words, folders and ports of their own |

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_provider_install_doctor` | provider install lane | this entry | see the pull request |

## Verification Proofs
Linux, macOS (27.0, arm64) and Windows 11 (PowerShell 5.1, npm 11.17.0) runs. npm runs used a scratch prefix and cache.

| What | Where | Result |
|---|---|---|
| Red first: six recovery and lock tests on the baseline | Linux | failed as expected, pass now |
| npm into a `\\?\C:\...` prefix | Windows | exit 1, 'Maximum call stack size exceeded' (npm 10.9.11, 11.17.0, 12.2.3) |
| The script at `0414c0d766` updates a real Codex | Windows | 0.170.0 to 0.180.0, exit 0 |
| Update while codex.exe runs, then again once it stopped | Windows, `0414c0d766` | exit 0 twice, no folder left |
| Second update while the old codex.exe still runs | Windows, `0414c0d766` | failed 3 of 3 (EBUSY, files of two versions), which led to the last part of decision 3 |
| The same second update, and plain npm for comparison | Windows, `89bb91f70a` | the script: exit 0, one version everywhere; plain npm: EBUSY and files of two versions, which the script then repaired |
| npm killed half way, then the script without and with a network | Windows, `89bb91f70a` | old version kept and starting, then the latest, no leftover |
| A move inside a folder changes that folder's write time | Windows, NTFS | yes, at once |
| npm killed half way, then the script without and with a network | Linux (npm 10.9.9), macOS (npm 10.9.4) | old version kept and starting, then the latest, no leftover |
| Cancel half way through an update | Linux | exit 143, old version starts |
| Library tests of eight crates, `electron_run_as_node`, Clippy, fmt | macOS, `25dd66f5a8` | 3023 passed, 0 failed, 2 ignored; 1 passed; clean |
| `goat2 doctor` on real data folders | Linux, macOS, Windows | 0.5 to 5 s on a quiet machine, no file made in the data folder |
| Database check with GOAT stopped, on copies of 12 real databases | Linux | all read through, no file made or changed; one damaged on purpose was found, exit 1 |

What real doctor runs corrected: Grok's `agent` as a broken Cursor, a CLI GOAT uses reported as missing, Node.js looked for on PATH only, 'PowerShell does not
start' caused by PowerShell 7's module path, and a version warning for a CLI that had updated itself since GOAT's last check.

## Open Gaps
- A leftover of an npm that runs in a terminal at the same time was tried with real npm on Linux only.
- NOT RUN: an install started from the app's own window on Windows and macOS. The scripts and the host's functions were run directly.
- NOT RUN: a real AppImage. Its variables are covered by unit tests.
- Without a network an install that has a leftover to clear ends after about two and a half minutes on Windows: npm goes through its own retries twice.
- Not from this branch, on `goat2` at `e3bc64ff81` too: five provider tests fail on Windows, two `read_after` tests of the thread store hang there, and
  `goat2-host-core` is at 88,049 lines of 88,000.
- The doctor asks each CLI for its version. Codex writes a small folder under `~/.codex/tmp` when asked.

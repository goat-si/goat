# Provider CLI install, PATH and `goat2 doctor`

## Goal
Installing, updating or repairing a provider CLI from GOAT works wherever the same command works in a
terminal, and `goat2 doctor` tells a person what is wrong with this machine and what to do about it.
Class C3 (host-kit, engine-api, host-engines, host-diagnostics, host-cli, host main).

## Baseline & Audit Evidence
Baseline `b27963d2f4` (2026-12-24). PR #7250 (`c408dbf64a`, open) already keeps the installer's output tail and
relaxes `$ErrorActionPreference` around `npm prefix -g`. This work does not repeat either.

| # | Root cause | Where (baseline) | Source |
|---|---|---|---|
| R1 | An update of a Codex found through its npm shim asks npm for a verbatim prefix (`\\?\C:\...`): the check resolves `codex.cmd` to the native exe in `node_modules`, and `fs::canonicalize` returns that spelling | `install_recipes_windows.rs:314-321`, `windows_program.rs:355-358` | inferred from code, Windows run pending |
| R2 | A stopped npm install leaves `.<name>-<8 characters>` beside the package. npm derives that name from the path, so every later install fails with ENOTEMPTY. GOAT's own cancel and timeout stop npm that way | `install_recipes.rs:257-268` | observed: npm 10.9.9 exits 217 until the folder is gone |
| R3 | `[ -w "$prefix/lib" ]` misses a root-owned `lib/node_modules` or `bin` (left by one `sudo npm install -g`), so npm fails with EACCES where `~/.local` would have worked | `install_recipes.rs:266-268` | inferred from code |
| R4 | AppImage variables (`LD_LIBRARY_PATH`, `PYTHONHOME`, `ARGV0`, ... under `$APPDIR`) reach installers and CLIs. Only the ACP registry's sign-in hash drops them | `env_scrub.rs:149-163`, `auth_state.rs:41-86` | inferred from code |
| R5 | A Windows PowerShell child inherits PowerShell 7's `PSModulePath`, and its own cmdlets then fail to load | `install_recipes.rs:829-864` | Windows run pending |
| R6 | The host's PATH is fixed at start. Node installed afterwards is not found, though the failure says "Install Node.js, then Install again" | `install_recipes_windows.rs:182-186` | inferred from code, Windows run pending |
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
3. **npm leftovers**: under the npm lock the script removes `.<name>-<8 alphanumerics>` beside the package. When the package
   folder itself is missing, the leftover is the only good copy and is moved back first.
4. **Prefix choice**: npm's own prefix only when `lib/node_modules` and `bin` are writable too, else `~/.local`.
5. **Windows**: the plain spelling of the prefix, no inherited `PSModulePath` for a PowerShell child, and before an install and after
   it the folders the registry's PATH gained since the host started are appended to the host's own PATH (Windows only, where changing the
   environment is thread safe).
6. **Before a first install** (the check does not know a copy): a CLI already on the host's PATH that is this provider's and answers
   `--version` ends the install as succeeded, and the check runs again. Update and repair always run the installer.
7. **Failure sentences** for causes that have a fix: the CLI is in use (EBUSY, EPERM, ETXTBSY), node is missing for npm,
   scripts blocked by policy. GOAT never works around a machine's PowerShell policy.
8. **`goat2 doctor`** with no flag runs every check read-only and works with the host stopped. Each check has an id, a status (ok, warn, fail,
   skipped), one sentence and a fix. `--json` prints the same. Exit 0 without a failure, else 1. The existing `--storage` and
   `--reindex-threads` stay as they are.
   - Host: data folder, owner and access, lock against record against process against `/health`, leftover record, version against this CLI, free space.
   - Databases: size, WAL size, header, access, `quick_check` of the card index when that needs no write.
   - Providers: every copy found, the one GOAT starts, version, shadowed or broken copies, sign-in and version as the running host sees them,
     and a CLI this terminal finds but the host does not.
   - Machine: node and npm, npm prefix access, npm leftovers, curl and bash, open file limit, and on Windows PowerShell policy and `PSModulePath`.
9. No line is added to `goat2-host-core`.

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
Windows: the same unit tests on a Windows machine, and an update of a scratch npm install through the real script.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_provider_install_doctor` | provider install lane | this entry | in progress |

## Verification Proofs
In progress.

## Open Gaps
In progress.

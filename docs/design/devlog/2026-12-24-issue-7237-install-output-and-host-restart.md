# Issue 7237: installer output in provider failures, and `goat2 host restart`

## Goal
- A failed `provider.install` (install, update, repair, remove) says why: the end of the installer's own output, with
  secrets removed, is in the result and in the host log.
- `goat2 host restart` stops this data folder's running host and brings a new one up. It refuses while threads work,
  unless `--force`, and it never signals a process it has not proven to be that host.

Items 1 and 3 of the issue (bulk delete, automatic updates that keep waiting) are not part of this work.

## Baseline & Audit Evidence
Baseline `5e107bed94` (`goat2`, 2026-12-24). Read from code.
1. `crates/goat2-host-engines/src/providers/install_recipes.rs` keeps a 16 KiB tail of stdout and stderr only to
   classify the failure. `describe_failure` (`install_recipes_windows.rs`) drops it, and nothing is logged. All built-in
   drivers (codex, claudeAgent, cursor, opencode, antigravity, pi, grok, omo, muse, fx) go through this one runner.
2. The same runner drops the output of an installer that passed its deadline, the reason a process did not start, and
   npm's stderr on removal.
3. The Windows vendor script ends with `exit 1` and no output when the download is empty or answers anything but 200.
4. The Windows npm script reads `npm prefix -g` with `2>$null` under `$ErrorActionPreference = 'Stop'`. Windows
   PowerShell 5.1 turns a native program's redirected stderr into a terminating error there, so an npm warning alone
   ends the script with exit code 1. This is not shown to be the reporter's cause: an update of an npm-installed Codex
   normally takes the repair branch, which ends before that line.
5. Runtime updates from the Update dialog (`fleet_updater/entries.rs`) and ACP Registry installs
   (`goat2-engine-acp/src/registry/install.rs`) already return redacted output. The Update dialog's failure is not in
   the host log.
6. `goat2-host stop` and `goat2-host service restart` exist. The `goat2` CLI has neither, and `service restart` does
   not ask whether work is running.
7. `POST /lifecycle/stop-if-idle` closes admission before it reads idle (#4768), but refuses a service host and a caller
   without a replacement version. `POST /lifecycle/stop` stops whatever runs.

## Decisions
### Installer output
- **D1** One new module, `providers/installer_output.rs`, turns the raw output into text. stdout and stderr keep a tail each
  (a credential split by the other pipe's text would match no rule), cleaned separately and joined with stderr last: whole
  lines only once the front was cut, terminal escapes and control characters removed, the last state of a progress line
  kept, a private key whose first line was cut removed, values of this process's credential-named environment variables
  removed, then `redact_diagnostic`, then the home folder written as `~`.
- **D2** The result's `message` keeps today's sentence and adds "Last output:" with at most 12 lines and 1,000 bytes. The host log
  gets at most 4 KiB as a warning with driver, operation and exit code.
- **D3** Output is added to every non-zero exit, a passed deadline, a CLI that is not found after a successful install and a
  failed removal. Exit 90 (missing npm, curl or bash) and 92 (unsafe redirect) stay as they are: the sentence is the cause.
- **D4** A process that did not start names the system's error. The Windows script says which HTTP status it got or
  that the download was empty, writes UTF-8, and no longer dies on an npm warning (finding 4).
- **D5** `message` is an existing nullable string, so no contract change and older clients show it.
- **D6** A failed runtime update from the Update dialog is logged once, where its result is made.

### `goat2 host restart [--force]`
- **D7** One exchange proves and stops: read `host.json` once, then on one connection check `/health` (pid, instance, owner,
  data folder) and send the stop. No signal is ever sent. A host that does not answer as its record is left alone.
- **D8** Without `--force` the host decides idle itself, under its admission fence: `stop-if-idle` with the instance and the new
  header `x-goat-explicit-stop: 1`, which works for every owner through its own method under the lifecycle lock. A mismatched
  instance has its own refusal. This build's version is sent too, so an older app-owned host still decides under its
  fence. Any other older host refuses (`detached`, `incompatible_replacement`). Then `busyThreads` is read and
  `/lifecycle/stop` is sent only at 0, and the result says so (`idleCheck: "read"`): a run that starts in that one round trip is
  interrupted. With `--force`: `/lifecycle/stop`.
- **D9** Who starts the new host, decided before the stop:
  - app: the record is app-owned and has an `ownerId`. Its supervisor starts it.
  - manager: launchd or systemd reports this host's pid as its own main pid. It starts the host.
  - Both get 90 s from the end of the old host, and are done as soon as another instance answers.
  - this command: everything else. An installed service that is not running this host, and every Windows task, goes through
    `goat2-host service restart` first. A host with no service is started directly: the running host's own executable, read
    before the stop, as `serve --data-dir <dir> --port <port>`, detached, with the host identity variables removed. The path must name an existing
    `goat2-host` file: Linux marks a binary an update replaced with `(deleted)`, then the file now at that path is used. If it
    is gone, the `goat2-host` beside this CLI is used. With neither, nothing is stopped. When both are versions of one install,
    the CLI's is used, so a restart after an update runs the new version.
  - The service is read and restarted by the `goat2-host` program, with the data folder as `host.json` spells it. `goat2.exe` would
    read its own host's Windows task as another program's, and a service is named after that text.
  - `service restart` runs only while the manager reports no live process, and is tried again for 90 s: a process that is
    just coming up is waited for, and Task Scheduler can name the old pid for a moment.
  - When the app or the manager does not bring one up in time, this command does, through the manager first.
- **D10** When this command does the starting, two checks run before anything is stopped. The host is not an ancestor of this
  command (a GOAT thread or terminal ends with its host), and on Windows `breakaway_preflight` passes, so the new host
  outlives this command's job. A direct start uses `spawn_detached_checked` there.
- **D10a** An accepted stop is waited for up to 180 s: the recorded process has exited and `ensure_host_absent` passes. Only then
  is a host started. A started host that exits (75, the folder is still held) is started again after 5 s, for at most 90 s.
  `serve --wait` is not used: a leftover waiter would take the folder over when the app quits. A lost reply to the stop
  counts as accepted when the host says it is stopping or is gone.
- **D10b** While this command is the only one that can start the next host, a closed terminal, a dropped SSH session or Ctrl+C
  does not end it (Unix). On Windows it still does.
- **D11** Done means a host with another instance answers as its record and its recovery has ended, waited for up to 90 s. A
  failed recovery is an error, and one still running is named in the result. The result names both, who started it and how many
  threads were interrupted.
- **D12** Code lives in `goat2-host-service` (`host_restart.rs`) and `goat2-host-cli`. `goat2-host-core` gets only the header
  branch in `stop_if_idle`.

## Plan audit
Round 1 (Opus 5.6, high, 2026-12-24): 0 P0, 3 P1, 6 P2, 3 P3. The P1s were the inside check missing cases where this
command starts the host, no Windows job check before the stop, and no rule for a slow accepted stop. D8-D10a, D1 and D4 carry the
fixes.

Round 2 (same reviewer): 0 P0, 1 P1, 4 P2. The three P1s are resolved. The new P1 was a program path that no longer exists
after an in-place update. The reviewer asked for one added sentence in D9 and no third round. D9 and D10a carry it and the P2s.

## Known limits
- The desktop app counts the stop of a host it started as a crash of that host. It starts the next one after about 1 s, but
  pauses after 5 restarts in 10 minutes. Then this command starts a background host after 90 s, and the app attaches to it.
- A host this command starts itself gets this command's environment, not the old host's.
- An installer tail can still hold a private value that no rule, variable name or known shape identifies.

## Final review
Round 1 (Opus 5.6, high, 2026-12-24) of `1ac11444ea`: 0 P0, 1 P1, 4 P2, 6 P3. The P1: `goat2` read a Windows task as another
program's, so every restart of a Windows service host was refused. Fixed in `14b11432ec` with all P2s
except the Windows half of D10b, which is documented.

Round 2 of `14b11432ec`: passes, 0 P0, 0 P1, 0 P2, 3 P3. `0149e0c49d` reports a service that could not start the host and
names the Windows limit in the README. That commit was not reviewed again.

## Verification
Observed on Linux x64 at `0149e0c49d` (the later commit changes this entry only).

Failing first:
- Installer tests on the base's production code: 3 of 3 failed. The first got the reported text and nothing else,
  "codex: Codex's installer exited with code 1."
- `goat2 host restart` tests with the command not wired, as on the base: 4 of 4 failed with `unknown_command`. The tests added
  after review (service through the host program, recovery, closed terminal, npm and URL credentials) were not run
  against the code before their fix.

| Check | Result |
|---|---|
| `cargo test` goat2-host-engines, -service, -cli, -diagnostics | exit 0 (338, 822, 158 and 147 unit tests, 1 ignored, not from this change) |
| `cargo test -p goat2-host` host_restart_cli, lifecycle_routes, stop_cli, server_host_json, control_cli, http_guard, serve_first, service_cli | exit 0 (37 tests) |
| `cargo test -p goat2-host-core --lib lifecycle` | exit 0 (10 tests) |
| `cargo clippy --all-targets -- -D warnings` on the six changed crates | exit 0 |
| `cargo fmt --all -- --check` | exit 0 |
| `pnpm check:ratchets` | exit 0, `host-core-src-lines` 87,973 of 88,000 |
| `pnpm check:parity`, check-discipline, check-layers, check-testkit-links | exit 0 |

NOT RUN: any build or test on macOS or Windows, so the `cfg` branches for them are only read.
NOT RUN: the PowerShell installer scripts (their text is tested, no PowerShell on this machine).
NOT RUN: a restart through a real launchd, systemd or Windows task service (a fake `goat2-host` stands in), and one with the
real desktop app (a test plays its supervisor).
NOT RUN: workspace-wide tests and clippy, and CI.

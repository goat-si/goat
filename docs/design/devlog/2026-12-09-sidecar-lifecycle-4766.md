# Sidecar lifecycle hardening: hc and goat2-pen across updates (#4766)

## Goal

Updates and host stops must not kill, strand or block the companion daemons: herdr-core (`hc`) and the
host-managed `goat2-pen`. Issue #4766 (audited at `origin/goat2` `3f0af70281e`), distinct from #4756/#4767
(holder build mismatch, landed `543d99e430`). Base: `origin/goat2` `c05ee1f4a0`.

## Baseline & Audit Evidence

- `crates/goat2-host-terminal/src/terminal/service.rs` `TerminalService::new`: `stable_hc` only on macOS, so on
  Windows the core runs `<installDir>\resources\bin\hc.exe` (and `conpty\x64\OpenConsole.exe` beside it) and on
  Linux the AppImage mount or the server's `versions/<v>/hc`, paths an update locks, unmounts or deletes.
- Same file, `run_core_command`: `hc server start|restart` runs as a plain child. A host under its systemd user unit
  (`KillMode=mixed`, `SendSIGKILL=yes`, `crates/goat2-host-service/src/service.rs` `render_unit`) leaves the
  daemonized core in the unit's cgroup, so `systemctl --user stop` (every server update) SIGKILLs the core, its
  holders and every terminal. `crates/goat2-host-service/src/service/auto_update.rs` `updater_placement` already
  documents and solves the same cgroup problem for the updater with `systemd-run --user`.
- `adopt_core`: a core that qualifies for adoption but runs a terminal is kept and nothing re-arms the check
  (`adoption_pending` is cleared before the call; `older_core_restart_tried` stays false but the cached connection
  is returned as is), so it is never adopted for the host's lifetime once terminals close.
- `paths::stable_hc` renames the new bytes over `<data>/bin/hc` before `hc server restart`; a restart that fails
  leaves the old core running with its file replaced (it then refuses every new holder, #4756).
- `crates/goat2-host-core/src/core/host_lifecycle.rs` `Host::shutdown`: `pen_service.abort()` drops the
  managed-Pen task; the supervisor's own loop then SIGTERMs the child in the background, but `shutdown` returns at
  once, so the process exits before the 5 s grace (`pen_supervisor.rs` `RealPenProcess::terminate`).
- `crates/goat2-host-service/src/update/run.rs` `run`: `switch()` (launchers, including `~/.local/bin/goat2-pen`)
  runs after the service restart. The new host's Pen supervisor checks the node during that gap; `pen_node::service_target`
  sees the link still on the old version and writes the versioned path `versions/<v2>/goat2-pen` into the Pen unit,
  which a later version cleanup deletes.
- `crates/goat2-host-mesh/src/pen_node.rs` `service_target`: equality by `canonicalize` only, so a macOS stable
  copy (byte-identical, another path) never matches the `~/.local/bin` link.

## Plan

C4 (sidecar lifecycle across updates, process placement). Crates: `goat2-host-terminal`, `goat2-host-core`,
`goat2-host`, `goat2-host-mesh`, `goat2-host-service` (`update/run.rs` only). Scope guard: no change to
`fleet_updater`/`runtime_install*` (#4746-#4751), Windows service OEM/Defender (#4763), `apps/desktop` NSIS (#4764),
systemd/launchd unit templates (#4765). #4767's proactive and reactive rules stay as they are.

1. **hc runs from the data dir on every OS** (`paths.rs`, `service.rs`). `stable_hc` turns on for the bundled
   `hc` on Linux too (same `<data>/bin/hc` copy as macOS, without the macOS boot-volume rule). On Windows a
   running `.exe` cannot be replaced, so the copy is versioned: `<data>\bin\hc\<id>\hc.exe` plus the `conpty\` tree
   from beside the bundled `hc.exe` (`<id>` = FNV-1a 64 of the copied files, checked byte for byte after copying).
   Older `<id>` folders are removed only after a start or restart succeeded, and only once their `hc.exe` could be
   deleted (Windows refuses to delete a running image; the core and every holder run that same file, and the folder's
   `OpenConsole.exe`/`conpty.dll` belong to those holders), so a folder in use is left whole. One data dir, one host.
2. **No overwrite before a successful restart** (`paths.rs`, `service.rs`). Unix staging keeps the replaced file as a
   hard link `bin/.hc.prev` (same inode, so macOS `dev:ino:mtime:size` identity is restored by renaming it back). A
   failed `hc server restart` renames it back only when the core that answers started before the restart attempt
   (`server.status` `uptime_ms`); any other outcome keeps the new file. Done under the connection lock; a crash
   in between leaves `.hc.prev` for the next staging to clear, and #4767's reactive restart covers that core.
3. **Linux systemd: hc outside the host's unit** (`service.rs`). When `/proc/self/cgroup` puts the host in a
   `.service` (not `user@`), the user bus is reachable and `systemd-run` is on PATH, `hc server start|restart` runs
   as `systemd-run --user --scope --collect --quiet --unit goat2-hc-<pid>-<ms> -- <hc> server <action>`, so the core
   and its holders live in their own scope (a scope lives while any process in it does). Otherwise as today, with a
   warning when inside a service; a scoped start that fails is tried once as a plain child (warned) so terminals
   still open.
4. **Deferred adoption re-arms** (`service.rs`). When `adopt_core` keeps a qualifying core only because terminals
   run, it records the deferral; a later caller that may start a core, holding the only handle of the cached
   connection, checks again (at most every 5 s) and restarts once the count is 0. Rules for which core qualifies are
   #4767's (older version, or idle, from before this host and holder-less); a newer core is still kept (two
   channels' hosts share one core; the reactive refusal path covers a rollback whose holder is refused).
5. **Graceful Pen stop on shutdown** (`host_mesh.rs`, `facade_access.rs`, `host_lifecycle.rs`, `pen_service.rs`,
   `server.rs`). The managed-Pen task takes a stop signal: on it, it awaits `PenSupervisor::stop()` (SIGTERM, 5 s
   grace, reap) and ends. `Host::shutdown` sends the signal and awaits the task for up to 8 s, then aborts.
6. **Launchers before the restart** (`update/run.rs`). An approved restart switches launchers first, then updates
   the service, so the new host sees `~/.local/bin/goat2-pen` on the new version, and puts the previous link targets
   back when the service update fails (Unix; Windows has no Pen service file, its order is unchanged). A declined
   restart still leaves launchers unchanged (pending).
7. **Byte-equal link counts** (`pen_node.rs`). `service_target` treats the `~/.local/bin` link as the bundled file
   when its target has the same bytes (macOS stable copy), keeping the unit on the link.

Tests (red first): Linux enables the stable copy for the bundled hc; a failed restart with the old core answering
restores `bin/hc` (same inode); a deferred adoption restarts once the running terminal finished; Windows versioned
staging layout and GC logic (pure functions, run on Linux); systemd placement argv/decision; `Host::shutdown` waits
for the Pen task's graceful stop; the managed Pen task stops its supervisor on the signal (child sees SIGTERM and is
reaped before the task ends); `service_target` byte-equal link; `run.rs` order (launchers switched before
`service::update` runs).

Gates: `cargo fmt --check`; `cargo clippy -p <crates> --all-targets -- -D warnings`; `cargo test -p
goat2-host-terminal`, `-p goat2-host-mesh --lib pen_node`, `-p goat2-host --lib pen_service`, `-p goat2-host-core
--lib` (shutdown), `-p goat2-host-service --lib update`; `pnpm check:ratchets`; `python3 scripts/v1-lift.py --check`;
`node scripts/check-discipline.ts origin/goat2 HEAD`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_sidecars-4766` | lane SIDECARS-4766 | crates above, this entry | see PR |
| `goat2_sidecars-4766-closeout` | lane #4766 close-out | U1, U2, this entry's close-out | code head `447b7fcb204`, see PR (2026-12-13) |

## Verification Proofs

- Plan audit round 1 (Codex gpt-6.1-terra xhigh, task thr_5b7be1f4): FAIL with five P1s. Folded: Windows GC gated on
  deleting the build's `hc.exe` (no folder rename as proof); `.hc.prev` restore only for a core that predates the
  restart, under the connection lock; launchers restored on a failed service update. Kept with reasons (see Open
  Gaps): the plain-child fallback when no user manager is reachable (fail closed would stop every terminal on such
  hosts), adoption checked at the next start-capable caller (the restart only matters before an open, which is such a
  caller), #4767's newer-core and current-holder rules (two channels' hosts share one core).
- Red first (fix removed, test kept): `a_core_kept_for_a_running_terminal_moves_once_none_runs`,
  `a_failed_restart_puts_the_running_cores_hc_back`, `a_restored_stable_hc_is_the_replaced_file_again`,
  `versioned_hc_copies_hc_and_conpty_into_one_folder_per_build` (4 FAILED); `shutdown_waits_for_the_pen_service_to_stop_its_pen`,
  `the_stop_signal_ends_the_managed_pen_with_sigterm_before_the_task_ends`,
  `launchers_switch_before_the_update_and_back_when_it_fails`, `service_target_keeps_a_link_to_a_file_with_the_bundled_bytes`
  (4 FAILED). All pass with the fixes.
- `cargo test -p goat2-host-terminal` -> 77 passed, 3 ignored (real hc). `cargo test -p goat2-host --lib pen_service::`
  -> 21 passed. `cargo test -p goat2-host-core --lib pen_shutdown_tests` -> 2 passed. `cargo test -p goat2-host-service
  --lib update::` -> 96 passed. `cargo test -p goat2-host-mesh --lib pen_node` -> 12 passed.
- C-gate round 1 (Codex gpt-6.1-terra xhigh, task thr_cbeb5d27) on `e643ad50b8`: FAIL, two P1s and a P2, fixed in
  `5034821c5a`: a failed restart restores the old `hc` unless the core that answers is known to have started after the
  attempt (a status without `uptime_ms` restores; test case added); `stable_hc` refuses to replace an `hc` it cannot keep
  a hard link to; a launcher switch that fails part way is rolled back (test case added).
- Ratchets: `pnpm check:ratchets` exit 0 (`windows-visible-child` kept at 0 with `no_console_window` on both hc commands;
  `paths.rs` tests moved to `paths_tests.rs` to stay under 1000 lines; two public-API Pen supervisor tests moved to
  `crates/goat2-host/tests/pen_supervisor_public.rs` so `goat2-host-src-lines` does not grow). `python3 scripts/v1-lift.py
  --check` 0 problems. `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- Final suites on the `5034821c5a` tree (`9b882f3a65` changes only the fake child of one test, run 50 times below): goat2-host-terminal 77 passed / 3 ignored; goat2-host-service `update::` 96; goat2-host-core
  `pen_shutdown_tests` 2; goat2-host `pen_service:: pen_supervisor::` 36 and `--test pen_supervisor_public` 2;
  goat2-host-mesh `pen_node` 12. `cargo clippy` on the five crates `--all-targets -D warnings` clean; `cargo fmt --check` clean.
- Load proof (this Linux VM, 4 cores, a busy loop on each, `RUST_TEST_THREADS=4`): the three new fake-child tests, 50 runs.
  The first round failed 1/50: the fake goat2-pen wrote its pid before its TERM trap was in place. Fixed in `9b882f3a65`
  (trap first, then the pid); then 50/50 passed.

## Open Gaps

- C-gate round 2 (codex xai/grok-4.7 xhigh, task thr_cbe75d27, owner directive 2026-12-09) on `9b882f3a65`: PASS-WITH-FIXES,
  no P0/P1; the three round-1 fixes confirmed, #4767 not regressed, the Windows-only paths read clean.
- P2 (fix forward, round 2): `restart_core` restores the replaced `hc` only when a core answers after a failed restart; a
  failed restart followed by a core that does not answer hello, or a failed fallback start, drops the hard link and the
  next staging deletes it (`crates/goat2-host-terminal/src/terminal/service.rs` `restart_core`). #4767's reactive restart
  covers that core.
- P2 (fix forward, round 2): `Host::shutdown`'s 8 s Pen budget covers the supervisor loop's 5 s grace, but a quit during
  `catch_up_node` (its node-ready wait is up to 20 s, no shutdown watch) is still aborted at the budget
  (`crates/goat2-host/src/pen_supervisor.rs` `catch_up_node`).
- Acceptance is partial; this change does not close #4766 by itself (Refs, not Fixes).
- NOT RUN: Windows (no Windows target or machine here: `versioned_hc`/`sweep_builds` run on Linux in tests; the PR's
  Windows cross-check compiles them), a real systemd user manager (this VM's user manager is offline; placement is
  covered by unit tests of the decision and argv), macOS.
- A Linux host whose service cannot reach the user manager or `systemd-run` keeps the core in its unit (warned), so a
  service stop still ends its terminals there. A core started before this change lives in the unit until the next
  service stop; the next start puts it in a scope.
- Proactive adoption keeps #4767's rules: a newer core (a rollback, or another channel's newer host) and a core with
  a current holder are kept; a rollback whose holder is refused is restarted by #4767's reactive path.

- Windows external `goat2-pen.exe` upgrade: Pen on Windows runs under a logon task (`goat2-pen up --supervise`,
  `pen/internal/cli/service_task.go`) whose supervisor restarts its daemon from the task's binary, so stopping the
  node from the host would bring the old binary back; it needs a Pen-side task refresh (Go, `pen/**`) and a Windows
  machine. Left alone with its diagnostic as today.
- Pen same-semver rebuilds: `goat2-pen` reports only `main.version` (`scripts/release/build-pen.sh`), no build id.
- An `hc.exe` already running from `<installDir>` when this ships still blocks that first NSIS update; the installer's
  handling is #4764.

## Close-out (2026-12-13): audit on `origin/goat2` `bd5406ab4264` and the last fixes

Base `bd5406ab4264` (contains #5582). #4791 (`6383937c07`) landed the host side and left the items above open; the
issue stayed open. Each finding of #4766 against that tip:

| # | Finding | State on `bd5406ab4264` | Evidence |
|---|---|---|---|
| 1 | Windows `hc.exe`/`OpenConsole.exe` in the install folder block NSIS | Live for a core that still runs from the install folder | New cores start from `<data>\bin\hc\<id>\` (`terminal/service/hc_process.rs` `stable_program`), but a core started before #4791, or one started from the bundled `hc` when that copy fails (same function, the "starts from the bundled hc" fallback), keeps its holders and `conpty\x64\OpenConsole.exe` in the install folder. The helper's `Stop-OwnedInstallSidecars` ends only `goat2-host`, `goat2-pen`, `cua-driver` (`apps/desktop/src/updates/windowsHelperScript.ts`), so `Get-Blocker` names `hc` for 300 s and the helper exits 2 with the old version started again. |
| 2 | Linux systemd SIGKILL, Linux Desktop unmount | Fixed by #4791, with two warned exceptions | `hc_process.rs` `core_placement`/`placement_for` (start and restart in a `systemd-run --user --scope`), `TerminalService::new` `stable_hc` on every OS. Exceptions, unchanged and warned in the host log: with no reachable user manager, or when the scoped start fails (`start_core` falls back to a plain child), the core lives in the host's unit and a service stop still ends its terminals; when the data-dir copy fails (`stable_program`), the core starts from the bundled `hc`. |
| 3 | `adopt_core` deferral, overwrite before restart, same-semver and rollback | Deferral and restore fixed by #4791; same-semver and rollback kept by decision | `terminal/service/connect.rs` `adopt_core`, `adoption_due`, `restart_core`. The deferred move runs at the next caller that may start a core (the next open, at most every 5 s), not at the moment the last terminal closes: the move only matters before a holder starts, and an open is such a caller. See Decisions. |
| 4a | `Host::shutdown` aborts goat2-pen | Fixed by #4791 | `goat2-host-core` `host_lifecycle.rs` `PEN_STOP_BUDGET`, `host_mesh.rs` stop signal. |
| 4b | Launchers switched after the restart; macOS stable copy never matches | Fixed by #4791 | `goat2-host-service` `update/run.rs` (switch before `service::update`), `pen_node.rs` `same_bytes`. |
| 4c | Pen unit pointed at a path that goes away | Live, same class as 2 and 4b | `pen_node.rs` `service_target` falls back to the bundled goat2-pen. A host running from an AppImage mount (`$APPDIR`) or from macOS App Translocation finds its bundled goat2-pen in a temporary folder, and `refresh_service` writes that path into the person's `goat2-pen.service` or plist. After GOAT quits, the unit cannot start Pen; the next host sees the service installed (`pen_supervisor/external.rs` `external_service_installed`) and waits in standby, so Pen stays down until the person runs `goat2-pen up`. The desktop's CLI links already refuse App Translocation for this reason (`apps/desktop/src/cliShim.ts` `syncCliShimsAtStartup`). This change stops new such units; one already written that way since the catch-up landed (#4448, `e802a383381`) is not repaired (follow-up: a standby check that the service's program still exists). |
| 4d | Windows external `goat2-pen.exe` never upgraded | Live; owner decision | `pen_supervisor/external.rs` `catch_up_node` leaves every Windows node alone. See Decisions. |
| 4e | Pen same-semver rebuilds | Kept by decision | See Decisions. |

### Plan (C4)

- **U1, the Windows update helper ends a terminal core left in the install folder**
  (`apps/desktop/src/updates/windowsHelperScript.ts`). `Stop-OwnedInstallSidecars` matches by exact shipped path instead of by process name
  anywhere under the install folder, and covers everything GOAT itself starts from `resources\bin` that can outlive the
  app: `goat2-host.exe` and the screen cells and MCP bridges it starts (`goat2-screen-cell.exe`, `goat2-acp-mcp-bridge.exe`),
  `goat2-pen.exe`, `cua-driver.exe` and the two helpers it starts (`cua-driver-uia.exe`, `cua-cursor-theme.exe`), the terminal
  daemon `hc.exe` (the core and its holders run that one file) and `conpty\x64\OpenConsole.exe` (the console host the
  holders start), the layout `scripts/release/package-platform-release.ts` stages. Paths compare ordinally, ignoring case
  (`Test-OwnedPath`, no culture rules). A same-named process anywhere else (a nested install of another channel, a data
  dir inside the install folder, a system OpenConsole) and anything else, the `goat2.exe` CLI a person runs included, is
  never touched and still blocks. Each match is pinned before it is checked again and ended: `$p.Handle` opens the process
  and the .NET `Process` keeps that handle, so the pid cannot be reused while `MainModule` is read, and `Kill` uses the same
  handle. A path written in another form (a reparse point) does not match and fails closed. The sweep keeps its timing:
  once, after the app exited and the 1.5 s grace; ending the host closes the jobs its other children run in. Terminals
  running in a core from the install folder end with it, those of another channel's host too (the core is per user
  session): an update cannot replace a folder they run from, and waiting only blocks it (300 s, then the old version
  again). Cores started from the data dir (every core since #4791 unless its copy failed) are never touched.
  Tests: `apps/desktop/src/updates/windowsUpdateInstaller.test.ts` (red first): the helper ends exactly those nine shipped
  paths, compares whole paths ordinally, pins the handle before reading the path again and killing, and sweeps once
  after the grace. Real Windows (`scripts/release/windows-update-e2e.ts` case 9): probe copies at the shipped `hc.exe` and
  `OpenConsole.exe` paths keep running after the app quits while a probe named `hc.exe` runs from another folder under the
  install folder: the helper ends the shipped two, leaves the nested one and names it as the blocker (exit 2); with only
  the shipped ones running, it ends them and the update installs. Cases 4 and 8 now expect the result record's current
  shape (`helperExitCode`, `reason`), which they had not followed.
- **U2, a Pen service never moves onto a temporary folder** (`crates/goat2-host-mesh/src/pen_node.rs`; the caller,
  `crates/goat2-host/src/pen_supervisor/external.rs`, is unchanged, so `goat2-host-src-lines` does not grow). Before
  `refresh_service` changes or restarts anything it resolves
  the executable the definition would run after the refresh (the new target, or the current program when it stays),
  links followed, and refuses when that file lies in a folder that goes away once this GOAT quits: inside `APPDIR` (the
  AppImage mount; `Temporary::of_this_process` reads it, an AppImage host inherits it from the app), inside macOS App
  Translocation, or on a read-only volume under
  `/Volumes` (a disk image run in place; the desktop's own update check uses the same three signals,
  `apps/desktop/src/updates/updateInstallation.ts`). The definition and the running node are left as they are and the
  catch-up reports why. A `~/.local/bin` link to a lasting file with the bundled bytes is still used.
  Tests (red first) in `pen_node_tests.rs`, the read-only probe injected: a unit and a plist on an older program are not
  rewritten to a bundled goat2-pen under `APPDIR`, `AppTranslocation` or a read-only `/Volumes` folder (only the
  read runs, the file is unchanged); a `~/.local/bin` link that resolves into `APPDIR` is refused the same way; a
  definition that already names a file under `APPDIR` is reported and not restarted; a link to a lasting same-bytes
  file is still chosen while the bundled copy is temporary.
- Gates: `node --test src/updates/windowsUpdateInstaller.test.ts` in `apps/desktop`; desktop typecheck;
  `cargo test -p goat2-host-mesh --lib pen_node`; `cargo test -p goat2-host --lib pen_supervisor`; `cargo clippy -p
  goat2-host-mesh -p goat2-host --all-targets -- -D warnings`; `cargo fmt --check`; `pnpm check:ratchets`;
  `node scripts/check-discipline.ts origin/goat2 HEAD`; `python3 scripts/v1-lift.py --check`. PR labels: `ci:web`
  (desktop), `ci:rust-test`, `ci:rust-full`.

### Decisions

- **hc rollback and same-semver (4/3):** #4767's rules stay. The core is per user session, not per channel
  (`terminal/paths.rs` `core_socket`: `herdr-core-<user>-default`, `<runtime>/herdr-core/default.sock`), so a Nightly
  and a Release host on one machine share it; moving a newer core back would make them take it from each other. A kept
  core starts holders from its own file, which a host replaces only when it restarts that core (`program_to_start` runs
  only on start and restart), so a newer or same-version core keeps opening terminals, and a build refusal still
  restarts it (#4767 `recover_refused_holder`). herdr-core ships one build per pinned version
  (`scripts/release/release-types.ts`), so a same-version rebuild has no source.
- **Pen same-semver (4e):** Nightly and release goat2-pen versions differ per build (`0.1.0-nightly.<date>.<n>`) and
  `goat2_fleet::auto_update::compare_versions` orders the pre-release; an unversioned dev build never replaces anything.
  No build id is needed.
- **Windows external Pen (4d), owner decision:** a node someone started with `goat2-pen up` on Windows runs under a
  logon task whose supervisor restarts the daemon from the task's own binary (`pen/internal/cli/service_task.go`
  `runSupervised`), usually the standalone install (`pen/install/install.ps1`, `%LOCALAPPDATA%\Programs\goat2-pen`).
  Bringing it onto the bundled goat2-pen needs a Pen-side task refresh in one task turn (Go) and a product choice
  between pointing the task at the desktop's install folder (the next NSIS update then ends it until the next sign-in)
  and updating the standalone install in place, plus a run on a real Windows account. Left as it is: the host reports
  it and attaches. A Pen task running from a desktop install folder is already ended by the helper (`goat2-pen` is an
  owned name) and the host then runs its own node from the new bundled goat2-pen.
- **One sweep, no holding back (A-Gate round 1 P2, round 2 P1; C-Gate round 1 P1):** a sidecar that starts after the
  sweep blocks the update as any other process would. Sweeping on every wait turn could end the host of a GOAT the
  person starts again (A-Gate round 2). Holding the sweep back while any other process ran from the folder (tried during
  the build) deadlocked on children that end only with the host's kill-on-close job (screen cells, cua-driver helpers;
  C-Gate Grok round 1), so the sweep stays where it was: once, right after the app quit and its grace.
- **#4791 P2s:** unchanged. A failed restart whose core then does not answer drops `.hc.prev`, and #4767's reactive
  restart covers that core. A quit during `catch_up_node` is aborted at the 8 s budget, after the reload in the normal
  case.

### Verification (code head `447b7fcb204`, branch `goat2_sidecars-4766-closeout`)

- Red first. U1: the #4766 case in `windowsUpdateInstaller.test.ts` failed on the unchanged helper ("the sidecars are named
  by their path in the install folder"), and again for each later step of the list, then passed. U2: with the refusal in
  `refresh_service_with` disabled, `a_systemd_unit_is_never_pointed_at_the_appimage_mount` and
  `a_launchd_job_is_never_pointed_at_a_translocated_or_disk_image_copy` FAILED (the unit was rewritten, `launchctl` ran);
  restored, 17/17 `pen_node` tests passed.
- Real Windows (DESKTOP-7ITA50E, a scratch clone at `447b7fcb204`, Node 22.14 with `--experimental-strip-types`, portable
  NSIS 3.10, started through WMI `Win32_Process.Create` so the helper runs outside GOAT's job):
  `scripts/release/windows-update-e2e.ts` exited 0 with PASS 0, 1, 2, 3, 4, 6, 7, 8, 9, 5, including "PASS 9 #4766 shipped hc
  and OpenConsole ended by path, a nested hc.exe left and named, then installed"; probe, its uninstall key and the scratch
  folders were removed. Earlier attempts: inside GOAT's job (an agent shell, a scheduled task) case 1 is refused by the
  launcher's own job check, as designed; the first run outside it (`3bef3285e1b`) failed case 4 on the result record's current
  shape, which cases 4 and 8 now expect.
- Local, macOS, at `447b7fcb204`: `cargo fmt --all --check` exit 0; `cargo clippy -p goat2-host-mesh -p goat2-host --all-targets -- -D warnings`
  exit 0; `cargo test -p goat2-host-mesh` 290 passed, 1 ignored (with
  `--skip a_short_write_can_be_followed_by_shutdown_at_once`, below); `cargo test -p goat2-host --lib pen_supervisor` 16 passed;
  `cargo test -p goat2-host --test pen_supervisor_public` 2 passed; `pnpm typecheck` exit 0; `pnpm check:ratchets` exit 0;
  `pnpm check:i18n` exit 0; `pnpm check:frontend --changed origin/goat2` exit 0; `pnpm check:parity` exit 0;
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings; `node --test` of `windowsUpdateInstaller`, `sliceU1`,
  `updaterHardening` 67 passed.
- `pnpm --filter ./apps/desktop test`: 1758 tests, 1744 passed, 8 failed, none in a file this change touches or that imports
  the helper. Run alone, four pass (load timing) and four fail in this environment: `hostSupervisor.test.ts` (allocator
  settings; this shell inherits the live host's variables), `compileCache.test.ts` (changed on `goat2` since the base),
  `ScreenTabPdf.test.ts` (a time budget) and `DesktopShellEnvironment.test.ts` (a real `zsh -ilc` probe).
- `pen_dial::tests::a_short_write_can_be_followed_by_shutdown_at_once` hangs on this Mac at the base `bd5406ab426` as well
  (over 3 min, stopped); unrelated (no path from `pen_node`).
- Reviews: A-Gate gpt-6.1-terra xhigh, two rounds (`thr_bb2e86ed`). C-Gate anthropic/claude-opus-5-5 xhigh (`thr_e975ef95`):
  round 1 PASS (P2 cua helpers, P3s folded), round 2 PASS. C-Gate xai/grok-4.7 xhigh (`thr_a476f382`): round 1 FAIL (P1
  hold-back deadlock on host-job children, P2 culture-sensitive compare, P3 statvfs init; all fixed), round 2 PASS.
- A sweep before an update that then stays blocked (an unknown process in the folder) has already ended a legacy core
  and its terminals, as it ends the host, Pen and cua-driver today; case 9 shows it.

NOT RUN: a Windows build of `goat2-host-mesh` (its `cfg(not(unix))` branch; no Windows target on this Mac, toolchains
are owner-only; the coordinator's full CI covers it); a real AppImage, App Translocation or disk-image run of U2; a
Linux run; a real legacy herdr-core on Windows (probe copies at the shipped paths stand in).

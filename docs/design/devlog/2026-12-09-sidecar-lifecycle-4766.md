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

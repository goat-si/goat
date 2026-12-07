# Windows service task on a stable path (#4263)

Base: `origin/goat2` `a0578f2592` (tip `6a58c05b5a` checked 2026-12-07: no fix for #4263 on it, no open PR; #4129 made task paths compare in plain form, #4158 recorded the standard-token failure in the P1 backlog).

## P: what happened

On DESKTOP-7ITA50E the service task `\GOAT 2\goat2-host` started `%LOCALAPPDATA%\goat2-host\versions\<v>\goat2-host.exe`. Two faults followed from that one path.

- Every update had to rewrite the task. The task had been registered from an administrator session, so its DACL gave the signed-in user read access only (0x120089); the unelevated update from .2 to .3 rolled back when Task Scheduler refused the new definition.
- `goat2-host service status` from .4 rendered the task it would write itself (its own `versions\.4` path) and compared it with the registered one (`versions\.3`): "foreign or changed scheduled task; refusing change". Each build of one install treated the others' task as foreign. The desktop app never writes this task; `goat2-host service install` does (directly or through `scripts/install-goat2-server.ps1`).

fuck-powershell records both: `versioned-task-action-standard-token` (the failure and the stable-action direction) and `junction-empty-print-name` (a hand-built junction needs its print name).

## A: decisions

- The task starts `<prefix>\current\<unit>\goat2-host.exe`, where `<prefix>\current\<unit>` is a directory junction to `<prefix>\versions\<v>` (`crates/goat2-host-service/src/service/windows_stable.rs`). An update stops the service, repoints the junction (one `FSCTL_SET_REPARSE_POINT` on the existing junction), starts the task and verifies the version; the task definition is never touched, so a standard token completes it.
- Why a junction: the version folder holds hc, goat2-pen, Node, the helpers and `onnxruntime.dll`, which the host finds beside itself; a single-file copy would separate the host from them. A folder copy swapped by rename (the macOS `stable_install.rs` way) can be refused on Windows while a process that outlived the host (the hc core) keeps a file of the old folder open, and it doubles the install on disk. Standard users may create junctions; symbolic links need a privilege.
- Why not a launcher process (GOAT 1's `__service-launcher`, `apps/server/src/cloud/bootService.ts:554,716,1017` @ `98ff572b9c2`): the scheduler's EnginePID must stay the authenticated host pid that stop, restart and update check (P1 backlog), and a resident launcher would put another process there.
- Ownership: a managed build accepts a task that starts its install's stable path, or a version folder of the same install registered before the stable path existed; everything else in the definition must still match exactly. A task of another install, or another command, stays foreign.
- Migration: the first `goat2-host update` or `goat2-host service install` of a versioned task registers the stable path once. When Task Scheduler refuses (a task an administrator registered), the update rolls back as before, removes the junction it made and names the one elevated step (`goat2-host service install` from an elevated PowerShell of the same account).
- `service install` registers before it stops anything, and undoes its changes (definition, junction, running service) when a later step fails.
- `service install` leaves a task alone that already starts what it would register, so re-running the installer over an administrator-registered stable task needs no elevation. With `--no-start` (the installer) and a running service on the stable path, the junction is left alone (a running host finds its helpers through it) and the result says to run `goat2-host service install` to switch.
- `goat2-host update` reads the version folder the junction points at (`versionExe`) to decide whether the service is current, and compares plain Win32 paths (the canonical `\\?\` form never equalled a task command before).

## B: change

- `service/windows_stable.rs`: layout, junction create, repoint, read and remove through `DeviceIoControl`; the reparse buffer carries substitute and print names.
- `service/windows.rs`: the junction seam on `Manager`, ownership (`owned_command`, `resolve`), install, `status_for_update`, `update` and its rollback; `service-versioned-path` in `problems` for a task still to migrate; recovery commands for a stable task run the old build's `service install --no-start`.
- `update.rs` `service_is_current`; `scripts/install-goat2-server.ps1` names `goat2-host service install` as the way to switch.

## C: checks

- `cargo test -p goat2-host-service --locked` (Linux): 407 passed, 1 ignored (after round 2).
- Red first, each by putting the old behaviour back: `every_build_of_one_install_recognizes_its_task` failed with "foreign or changed scheduled task; refusing change"; `update_of_a_stable_task_repoints_and_never_registers` and `installing_another_build_repoints_without_registering_the_task` failed on the scripted Task Scheduler refusal; `update_current_reads_the_version_a_stable_task_starts` failed its first assertion.
- `cargo fmt --check`, `cargo clippy -p goat2-host-service --all-targets --locked -- -D warnings` (Linux).
- `pnpm -r typecheck`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check` (0 problems), `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings).


## Review round 1 (terra xhigh, `b37699b98f`): CHANGES, fixed

- P1: `service install` over a running versioned task stopped it before registering; a refused registration left the host stopped. Install now registers first (nothing stopped yet; the junction is not used by a versioned task), and any later failure stops what it started, restores the original definition and junction and restarts the previous service (`a_refused_install_leaves_the_running_service_alone`, `a_failed_start_after_install_restores_the_previous_service`, both red on `b37699b98f`).
- P1: a scheduler start (logon trigger, restart on failure, a person's `/Run`) between the last check and the repoint could run a host whose helpers resolve to the other version. The checks after the repoint (`ensure_stopped`, host status, `ensure_host_absent`) find such an instance and the rollback stops it, points the junction back and starts the old version (`a_scheduler_start_during_the_switch_is_stopped_and_rolled_back`, a regression test: `b37699b98f` already passed it). Every GOAT command that changes the task holds the data dir's service lock; nothing in GOAT starts the task outside it. The same window existed for the versioned task (an instance started between stop and `/Create`).
- P2: a junction at the stable path is GOAT's only when it points at `<prefix>\versions\<v>`; anything else refuses install, update and status, and a rollback restores the junction only while it still points where the command put it (`a_junction_pointing_outside_the_install_is_refused`, red on `b37699b98f`).

## Windows run on DESKTOP-7ITA50E (`b37699b98f`, scratch prefix and data dir, task `\GOAT 2\goat2-host-6fffb791`)

- The published nightly.4 build installed a versioned scratch task; a copy of it in another folder answered "foreign or changed scheduled task; refusing change" (the #4263 symptom).
- The fixed build recognized it (`service-versioned-path`), and `service install` moved it to the stable path: task command and `(Get-Process).Path` both `<prefix>\current\goat2-host-6fffb791\goat2-host.exe`; `fsutil reparsepoint query`: Mount Point, Print Name Length 164.
- `service install` from build .2: the service ran .2 with a new pid, the task XML hash unchanged, the junction on .2; .1's status recognized the task; .1's `install --no-start` while .2 ran returned the warning and left the junction and pid alone. Uninstall removed the task; the junction was deleted alone and the version folder stayed.
- The live task's XML hash and the live host pid were the same before and after.
- `cargo test -p goat2-host-service --lib` (Windows): the junction test passed; one test compared `registeredExe` with a verbatim path (now plain) and clippy found a Unix-only helper unused on Windows (`fleet_updater_install_tests.rs` `local`, gated to Unix): both fixed in round 2.

NOT RUN: an administrator-registered task refusing the move (needs an elevated session to register it); a full `goat2-host update` from a signed archive on Windows (the same stop, repoint and start path ran through `service install`).


## Review round 2 (terra xhigh, `2f440f2fdf`): CHANGES, fixed (last round)

- P1: when `service install` could not confirm the original service stopped (a refusal, or a lost response after the host exited), the undo took any surviving original for a replacement, stopped it again and never restarted it. Install now ends after an unconfirmed stop with nothing else changed and says how to check and restart (`an_unconfirmed_stop_switches_nothing_and_never_stops_twice`, red on `2f440f2fdf`).
- P1: `--no-start` repointed a stable task found idle, with no check after the switch, so a scheduler start in between could leave a host on mixed versions. `--no-start` never repoints a task already on the stable path; it warns, and install or update switch it (`install_no_start_never_repoints_a_stable_task`, red on `2f440f2fdf`).
- P2: the install rollback re-registered the original over any changed definition. It now restores only over the definition it registered, read back right after `/Create` (`undo_never_replaces_a_task_changed_since_the_install`, red on `2f440f2fdf`: the old code reported "restored and restarted" over another build's task).
- P2, fix forward (backlog P2): detection after the switch is not exclusion. A host started by the scheduler in the moment of a repoint can run briefly with the other version's helpers before the update finds and stops it, and a host that has not yet written host.json cannot be stopped through the authenticated path (the rollback then refuses and prints recovery commands). A host-start handshake shared with the updater (the service host taking the data dir's service lock before it resolves anything beside itself) would close it without changing the task.

Second Windows run (`2f440f2fdf`): `cargo test -p goat2-host-service --lib` 274 passed, 1 ignored; clippy clean.


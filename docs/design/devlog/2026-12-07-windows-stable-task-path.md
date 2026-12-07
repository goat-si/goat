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
- `service install` leaves a task alone that already starts what it would register, so re-running the installer over an administrator-registered stable task needs no elevation. With `--no-start` (the installer) and a running service on the stable path, the junction is left alone (a running host finds its helpers through it) and the result says to run `goat2-host service install` to switch.
- `goat2-host update` reads the version folder the junction points at (`versionExe`) to decide whether the service is current, and compares plain Win32 paths (the canonical `\\?\` form never equalled a task command before).

## B: change

- `service/windows_stable.rs`: layout, junction create, repoint, read and remove through `DeviceIoControl`; the reparse buffer carries substitute and print names.
- `service/windows.rs`: the junction seam on `Manager`, ownership (`owned_command`, `resolve`), install, `status_for_update`, `update` and its rollback; `service-versioned-path` in `problems` for a task still to migrate; recovery commands for a stable task run the old build's `service install --no-start`.
- `update.rs` `service_is_current`; `scripts/install-goat2-server.ps1` names `goat2-host service install` as the way to switch.

## C: checks

- `cargo test -p goat2-host-service --locked` (Linux): 400 passed, 1 ignored.
- Red first, each by putting the old behaviour back: `every_build_of_one_install_recognizes_its_task` failed with "foreign or changed scheduled task; refusing change"; `update_of_a_stable_task_repoints_and_never_registers` and `installing_another_build_repoints_without_registering_the_task` failed on the scripted Task Scheduler refusal; `update_current_reads_the_version_a_stable_task_starts` failed its first assertion.
- `cargo fmt --check`, `cargo clippy -p goat2-host-service --all-targets --locked -- -D warnings` (Linux).


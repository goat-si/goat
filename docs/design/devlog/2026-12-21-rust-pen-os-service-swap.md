# Rust Pen OS Service Swap & Lifecycle Reconciliation (`go <-> rust`)

## Goal

Fix the real-world `pen impl mismatch: rust requested, running daemon is go` bug reproduced when toggling
**Settings > Machines > Labs > Rust Pen** (or setting `GOAT_PEN_IMPL=rust`) and restarting GOAT 2 on a machine with
an installed Pen OS background service (macOS LaunchAgent, Linux `systemd --user`, or Windows Task Scheduler logon
task), and harden every OS-specific service swap, auto-update, and rollback edge case across both directions
(`go -> rust` and `rust -> go`).

## Root Cause Analysis

1. The host reads `GOAT_PEN_IMPL` (highest precedence) and `HostSettings.penImpl` once at startup via
   `crates/goat2-host-mesh/src/pen_node_owner.rs` (`init_from_settings`) and locks the selection in
   `crates/goat2-mesh/src/pen/impl_select.rs` (`OnceLock<ResolvedImpl>`).
2. On a machine with an existing Go Pen service (e.g. `~/Library/LaunchAgents/si.goat.goat2.pen.plist` running
   `goat2-pen up --foreground --service`), the Go daemon stayed alive across GOAT restart.
3. Three stacked defects kept the host permanently stuck in `Standby`:
   - `installed_service` threw away the `ServiceFile` / Windows task metadata for Go services (`InstalledService::Go`
     carried no handle) and carried `None` for Windows tasks.
   - `switch_step` (`crates/goat2-host-mesh/src/pen_node_switch.rs`) immediately returned `Standby(IMPL_MISMATCH_GO)`
     when `PenImpl::Rust` saw `NodeAnswer::Go(_)` or `InstalledService::Go`, never reconciling the OS service or
     stopping an unmanaged Go daemon.
   - `refresh_service` (`crates/goat2-host-mesh/src/pen_node.rs`) carried a pre-Phase-4 guard (`refresh_refused`) that
     refused all service refreshes whenever `GOAT_PEN_IMPL=rust`, and `ProbeReady` accepted either Go or Rust on the
     control socket instead of verifying the requested `PenImpl`.

## OS Service Swap Pitfall Matrix

| OS / Manager | Pitfall | Mechanism / Error Code | Mitigation Implemented |
|---|---|---|---|
| **macOS `launchd`** | `KeepAlive` respawns old binary mid-swap | Rewriting plist before `bootout` races `launchd`'s supervision loop | Run `launchctl bootout gui/<uid>/<label>` **before** modifying plist |
| **macOS `launchd`** | Async unload race on `bootstrap` | Exit `5` (`EIO`) / `36` (`EINPROGRESS`) while old label is still tearing down; `3` (`ESRCH`) / `113` on already-unloaded `bootout` | Ignore `bootout` errors; poll `launchctl print gui/<uid>/<label>` until unloaded (bounded 20 × 100 ms); retry `bootstrap` on transient `5`/`36` |
| **macOS `launchd`** | `daemon.lock` / `control.sock` held by exiting Go daemon | New `goat2-pen-rust --service` hits `daemon.lock` and exits `0`; `KeepAlive: { SuccessfulExit: false }` never restarts it | Call `NodeReady::wait_stopped()` (polls socket until old mismatched daemon exits) before `bootstrap` |
| **macOS `launchd`** | Previously disabled job after `goat2-pen leave` | `bootstrap` fails with `EIO` (`5`) on disabled label | Run best-effort `launchctl enable gui/<uid>/<label>` before `bootstrap` |
| **macOS `launchd`** | Non-retryable domain/context error | Exit `125` (`Domain does not support specified action`, e.g. headless SSH with no Aqua session) | Fail fast without wasting 6 retry sleeps; surface clear diagnostic and roll back |
| **macOS `launchd` / BTM** | Duplicate Background Items / Login Items prompts | Creating a new plist path or changing `Label` triggers macOS BTM re-registration | Keep exact same `Label` (`si.goat.goat2.pen` / `si.goat.goat2.dev.pen`) and plist path; atomically replace only `ProgramArguments` via `plutil -replace` |
| **Linux `systemd --user`** | Missing session bus in SSH / cron / headless shells | `Failed to connect to bus: $DBUS_SESSION_BUS_ADDRESS and $XDG_RUNTIME_DIR not defined` | Derive safe fallback `/run/user/<euid>` (owner + non-group/world-writable check) and `unix:path=/run/user/<euid>/bus` in `SystemCommands` for `systemctl` |
| **Linux `systemd --user`** | `StartLimitBurst` / prior `failed` lockout | `systemctl --user restart` refused while unit is in `failed` / `start-limit-hit` state | Run best-effort `systemctl --user reset-failed <unit>` after `daemon-reload` and before `restart` |
| **Linux `systemd --user`** | Unit file exists on disk without live `systemd --user` (Docker / WSL / non-systemd) | `daemon-reload` fails (`Failed to connect to bus`, `System has not been booted with systemd`) | Restore original unit file atomically; skip futile rollback `systemctl` calls; surface actionable bus-unavailable diagnostic; anti-loop prevents retries |
| **Linux `systemd --user`** | `KillMode` / orphan cleanup | `pen.service` uses default `KillMode=control-group`; `restart` SIGTERMs old daemon and waits before starting new binary | Atomic unit write (`write_replacing` temp + rename) preserves `Restart=on-failure`, `RestartSec=2`, and `KillMode` |
| **Windows Task Scheduler** | UAC / elevation prompts | Writing system tasks or changing principal triggers elevation | Preserve `<LogonType>InteractiveToken</LogonType>` and `<RunLevel>LeastPrivilege</RunLevel>` from existing XML; stage temp XML in user-writable `pen_home` |
| **Windows Task Scheduler** | `schtasks /End` async teardown & `IgnoreNew` `/Run` drop | JobObject (`KILL_ON_JOB_CLOSE`) kills child asynchronously; `<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>` drops early `/Run` | Call `ready.wait_stopped()` after `schtasks /End` so `daemon.lock` / `control.sock` clear; retry `schtasks /Run` across transient errors; roll back original UTF-16LE XML on failure |
| **Windows Task Scheduler** | `ERROR_SHARING_VIOLATION` on temp XML staging | Reusing a static temp file path or leaving handle open during `schtasks /Create /XML` | Write unique `.pen-task-swap-<pid>-<seq>.xml` (UTF-16LE with BOM), drop handle before `schtasks`, remove immediately after |
| **Windows `AF_UNIX`** | Stale `control.sock` after unclean termination | Windows `AF_UNIX` binds a filesystem path that can linger after kill | Verified `crates/goat2-pen-node/src/control/listener.rs` removes stale `control.sock` before bind (under `daemon.lock`) |
| **All 3 OSes** | Missing or non-executable `goat2-pen-rust` | Tearing down Go when Rust cannot execute breaks Pen completely | Fail-closed `is_executable_file()` in both `resolve_pen_binary` (`missingRust`) and `reconcile_service` / `refresh_service_with` before any stop or mutation |
| **All 3 OSes** | Crashing replacement binary tight-looping service manager | Repeated `launchctl`/`systemctl`/`schtasks` every 5 s probe interval | Anti-loop guard bounded to `MAX_RECONCILE_ATTEMPTS = 1` per `(service target, wanted PenImpl)` per host process; caches and re-reports error without retrying |

## 4-Layer Wiring Table

| Layer | Files | Responsibility |
|---|---|---|
| **L1 — Selection & Binary Resolution** | `crates/goat2-mesh/src/pen/impl_select.rs`, `crates/goat2-host-mesh/src/pen_links/transport.rs` | `GOAT_PEN_IMPL` > `HostSettings.penImpl` > `Default (Go)` precedence (`OnceLock`); `is_executable_file()` ensures missing/non-executable `goat2-pen-rust` resolves to `None` (`pen_off = true`, `BinaryMissing`). |
| **L2 — Service Discovery & Cross-OS Mutation** | `crates/goat2-host-mesh/src/pen_node.rs`, `crates/goat2-host-mesh/src/pen_node_owner.rs` | `installed_service` preserves `ServiceKind` (`File` / `WindowsTask` / `External`) for both Go and Rust; hardened `load_launchd`, `systemctl --user` (`XDG_RUNTIME_DIR` fallback + `reset-failed` + bus-unavailable detection), and `refresh_windows_task` (UTF-16LE XML + rollback); `ImplProbeReady` verifies exact target `PenImpl` and `wait_stopped()`; `reconcile_service` enforces fail-closed + anti-loop. |
| **L3 — Supervisor Switch & Auto-Update Catch-Up** | `crates/goat2-host-mesh/src/pen_node_switch.rs`, `crates/goat2-host/src/pen_supervisor.rs` (`+0L`), `crates/goat2-host/src/pen_supervisor/external.rs` (`+0L`) | `switch_step` reconciles both `go -> rust` and `rust -> go` (OS services and unmanaged direct children), respects `down`/`left` stop markers, and automatically updates stale installed Rust services (`vA -> vB`) without reverting to Go. |
| **L4 — Updaters, Launchers & UI Status** | `crates/goat2-host-service/src/update/{publish,run}.rs`, `crates/goat2-host-service/src/service/activate.rs`, `apps/desktop/src/cliShim.ts`, `crates/goat2-host-ws/src/ws/feeds_status.rs`, `apps/web/src/settings/machines/PenImplLabsRow.tsx` | Server updater atomically syncs & rolls back optional `goat2-pen-rust` / `goat2-pen-rust.cmd` alongside `goat2-pen`; `feeds_status` pushes `host_status.penImpl` live on supervisor health changes (`notRunningRust` -> `runningRust`, or `missingRust`), with exact failure detail recorded in `HostDiagnostics.pen_impl.problem`. |

## Full-Repo Cutover Audit Findings

1. **CLI flag parity (`goat2-pen-rust` vs `goat2-pen`):** Verified in `crates/goat2-pen-cli/src/verbs/up.rs`: `--foreground`, `--service`, `--supervise`, `--zero-relay-anonymous`, and `--default-relays` (plus `GOAT2_PEN_DEFAULT_RELAYS=1`) match `pen/install/{si.goat.pen.plist,pen.service,pen-task.xml}` and `crates/goat2-host/src/pen_supervisor/process.rs` (`RealProcessSpawner`).
2. **Bidirectional state compatibility (`~/.goat2/pen/`):** Verified in `crates/goat2-pen-store/src/` and `crates/goat2-pen-node/src/runtime/daemon.rs`: D7 keeps identical JSON formats (`config.json`, `mesh.json`, `identity.key`, `daemon.json`, account/clients state), interoperable `daemon.lock` / `state.lock`, and `control.sock`. Swaps never write `down`/`left` markers and never mutate node identity or membership state.
3. **Auto-update `vA -> vB` while Rust Pen is enabled:**
   - **Found & fixed (1):** `crates/goat2-host/src/pen_supervisor.rs` only ran `catch_up_node` for `PenImpl::Go`, leaving an installed Rust Pen service pinned to stale `vA` across app/server updates. Fixed in `pen_node_switch.rs` (`switch_step`) so an installed Rust service running an older version than `cx.bundled` is automatically reconciled to the new `vB` `goat2-pen-rust` (staying on Rust Pen, never reverting to Go, fail-safe on error).
   - **Found & fixed (2):** `crates/goat2-host-service` (`update/publish.rs`, `update/run.rs`, `service/activate.rs`) only synced/rolled back `~/.local/bin/goat2-pen` (and `goat2-pen.cmd`), ignoring `goat2-pen-rust`. Extended to optionally sync & roll back `goat2-pen-rust` whenever shipped in the version directory without clobbering unmanaged files or breaking older archives without it.
4. **Settings > Machines > Labs > Rust Pen UI during swap & on error:**
   - Toggle copy (`settings.machines.penImpl.restartRust` / `restartGo`) explicitly instructs restart, matching the process-wide `OnceLock` selection.
   - During swap after restart: `host_status.penImpl.blocked = "notRunning"` shows `"The Rust version of Pen is not running yet. If this lasts, the host's diagnostics say why."` (`notRunningRust`). On swap completion, `report_pen_running(true)` wakes `feeds_status.rs` immediately and UI flips to `runningRust`. On swap failure, `HostDiagnostics.pen_impl.problem` captures the exact failure reason and logs it to `host.jsonl`.

## Open Gaps / Follow-Ups

1. **Inline swap error in `PenImplStatus` wire contract:** Adding an optional `problem?: string` field to `crates/goat2-contracts/src/pen_impl.rs` (plus `packages/contracts-rs` codegen and `PenImplLabsRow.tsx`) is a small follow-up slice if we want swap failures rendered directly inline under the Settings row without opening Host Diagnostics.
2. **Desktop macOS `cliShim.ts` (`~/.local/bin/goat2-pen-rust`):** `apps/desktop/src/cliShim.ts` currently syncs `["goat2", "goat2-host", "goat2-pen"]`; macOS Desktop swaps already point `si.goat.goat2.pen.plist` at the app bundle's `goat2-pen-rust` (and update it via `vA -> vB` catch-up), while adding optional `goat2-pen-rust` shim sync to `cliShim.ts` can land in a dedicated desktop/TS PR.
3. **Server install scripts (`scripts/install-goat2-server.{sh,ps1}`):** Both scripts already unpack `goat2-pen-rust` into `<prefix>/versions/<version>/`; creating an optional `~/.local/bin/goat2-pen-rust` symlink/shim at fresh install time can follow alongside `cliShim.ts`.

## Verification

Base `origin/goat2` at `8ea7191820`.

- `cargo fmt --all -- --check`: PASS (exit 0).
- `cargo clippy --locked -p goat2-host-mesh -p goat2-host-service --all-targets -- -D warnings`: PASS (0 warnings).
- `cargo test --locked -p goat2-host-mesh`: PASS (362 passed, 0 failed, 1 ignored: `pen_dial_e2e_tests` requiring `GOAT2_PEN_E2E_BIN`).
  - Covers macOS launchd (`bootout` -> `launchctl print` polling -> `plutil -replace` -> `enable` -> `bootstrap` with `5`/`36` retry and `125` fast-fail -> `kickstart`, `go <-> rust`, auto-update `vA -> vB`, rollback), Linux `systemd --user` (`XDG_RUNTIME_DIR`/`DBUS_SESSION_BUS_ADDRESS` fallback, `daemon-reload` + `reset-failed` + `restart`, D-Bus unavailable restore, `go <-> rust`), Windows Task Scheduler (`schtasks /End` + `wait_stopped()` + unique UTF-16LE temp XML `/Create /F` + `/Run`, rollback, `go <-> rust`), unmanaged direct child stop/spawn, fail-closed missing/non-executable binary, `GOAT_PEN_IMPL` override precedence, stop markers, and anti-loop retry bounds.
- `cargo test --locked -p goat2-host-service`: PASS (774 passed, 0 failed, 1 ignored), including `switch_launchers_syncs_optional_goat2_pen_rust_alongside_goat2_pen` and `windows_launcher_target_maps_both_go_and_rust_pen`.
- `cargo test --locked -p goat2-mesh`: PASS (238 passed, 0 failed).
- `pnpm check:ratchets`: PASS (0 regressions; `rust-file-lines-over-1000` 133/134; `crates/goat2-host/src` `+0L`; `crates/goat2-host-core/src` `+0L`).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (0 findings).
- `git diff --check origin/goat2 HEAD`: clean.

- `NOT RUN:` `cargo test --locked -p goat2-host --test pen_supervisor` runtime link on this Linux build machine (compilation verified via `cargo check --locked -p goat2-host --test pen_supervisor`, final link blocked by missing system `libstdc++-dev` for `ort`).
- `NOT RUN:` Live OS service manager execution (`launchctl`, `systemctl --user`, `schtasks` verified against deterministic `ServiceCommands` fakes).
- `NOT RUN:` Full workspace test suite and packaged macOS/Windows desktop auto-update E2E.

# Pen host Rust migration, lane P1-C: `goat2-pen-rust` CLI and the `GOAT_PEN_IMPL` host switch

## Goal

Lane P1-C of the Phase 0 blueprint ([2026-12-18-pen-host-rust-migration-phase0.md](./2026-12-18-pen-host-rust-migration-phase0.md),
P1-C row and "Host opt-in switch contract"). It ships the two Rust Pen executables with their first verbs and
the Go-oracle harness, along with the host switch that lets a host opt into them. With `GOAT_PEN_IMPL` unset, empty or `go`,
every host behaves exactly as before: same executables, same control requests, same supervisor. With `rust`, the host
runs `goat2-pen-rust` only, never sends a Go daemon anything but the checking `status` request, and never installs or
rewrites an OS service. Class C4 (host behaviour, control protocol).

## Baseline & Audit Evidence

Baseline: `goat2` at `62b313f8f6` (P1-0 scaffold, #6279). Observed by reading code at that commit:

- Every host control client goes through `goat2_mesh::pen::connect` (`crates/goat2-mesh/src/pen/control.rs:51,79,102`),
  except the Unix branch of the socket-first service dial, which opened `control.sock` itself
  (`crates/goat2-host-mesh/src/pen_dial.rs:273-276`). An audit of `socket_path()` callers and of `UnixStream::connect`
  in `crates/` found no other direct connect: `crates/goat2-host-cli/src/connect/pen_control.rs:121` uses the path only
  in a message, and `crates/goat2-host-core/src/ssh_connect.rs:95` is a test listener.
- `ControlError`, `WatchStale` and `PenOpenError` are matched outside their crates only with a `_` arm
  (`crates/goat2-host-cli/src/connect/pen_control.rs:128-135`, `crates/goat2-host-ws/src/account_http.rs:180-191`,
  `crates/goat2-host/src/pen_service.rs:744`), so new variants change no consumer.
- `ExternalPenStatus` is built with a struct literal in `crates/goat2-host/src/pen_supervisor/tests.rs:1065`, and
  `Snapshot` in two exhaustive initializers (blueprint round 5), so neither may gain a field.
- `crates/goat2-host/src` is capped by the `goat2-host-src-lines` ratchet: 14317 of 14339 lines at the baseline, 22
  lines of room.
- The gate command `cargo test -p goat2-host --test pen_supervisor` named a test target that did not exist yet.

## Decisions

1. **Wire contract (client half here, daemon half in P2-A).** The check line is exactly
   `{"op":"status","continue":true}\n`. It passes only a JSON object with `"impl":"rust"`, read within
   `IMPL_CHECK_DEADLINE` (2 s, Go's control dial timeout). The line is capped at 64 KiB, and bytes after its LF
   count as a mismatch. The refusal is `{"error":"pen impl: unverified client","code":"impl_unverified"}` (`IMPL_UNVERIFIED_CODE`).
   The rollback op is `{"op":"impl.yield"}\n`, and any answer without `error` is success (the Rust daemon will
   answer `{"t":"yielding"}`). All of these are constants in `crates/goat2-mesh/src/pen/impl_select.rs` and duplicated in
   `crates/goat2-pen-cli/src/control_client.rs`, because the CLI crate cannot depend on `goat2-mesh` without changing
   `Cargo.lock`. The daemon side waits for P2-A, the first lane with a daemon: the `continue` reply, the `impl` marker
   in `status`, `watch.snapshot`, `t=registered` and `t=ready`, the `impl_unverified` gate and `impl.yield`.
2. **Selection.** `goat2_mesh::pen::impl_selection()` reads `GOAT_PEN_IMPL` once per process. Explicit-selection twins
   (`connect_with`, `register_on_as`, `run_watch_as`, `try_open_as`, `pen_binary_for`, `impl_start_with`) let tests
   drive both paths without touching the process environment.
3. **Default path stays byte-for-byte.** `connect` with Go sends nothing of its own, and its `open_socket` is the old
   body. The probe's status request, its 64 KiB cap and its error texts moved to
   `goat2_host_mesh::pen_node::probe_node` unchanged. The only default-path additions fire on bytes Go never sends:
   `code: impl_unverified`, and an `impl` member other than `go`. They cover the status-prefix rule over the 64 KiB
   cap, the raw-frame check in `run_watch` and the `t=registered` / `t=ready` markers.
4. **`ExternalPenStatus` is now `goat2_mesh::pen::NodeStatus`** (re-export, same three fields), so the existing literal
   still compiles. The implementation reaches the supervisor through two new `HealthProbe` methods with defaults,
   `identify` and `yield_rust`, so existing fakes need no change.
5. **The ratchet moved the switch logic into `goat2-host-mesh/src/pen_node.rs`.** Socket probing, `yield_node`,
   `rust_rule` (rows 2 to 7), `switch_step`, `impl_start` (row 1 and diagnostics), the Windows task lookup and the
   refresh guard all live there. `ProbeReady`, `stop_unmanaged` and `bundled_version` moved there from
   `crates/goat2-host/src/pen_supervisor/external.rs` with the same behaviour, so `crates/goat2-host/src` ends at
   14336 of 14339.
6. **Supervisor wiring.** At the loop top every round asks `identify` and runs `switch_step`: attach, spawn path, or
   standby for one probe interval and then again. Catch-up runs only on the default path (D6). While attached, the
   periodic probe also uses `identify`: when the other implementation takes the socket, the loop goes back to the
   switch step instead of the spawn path, through the labeled `continue 'run`.
7. **Row 1** is decided before any supervisor or service loop exists: `spawn_managed_until` asks `impl_start` and,
   when `rust` has no executable, only waits for host shutdown.
8. **Row 6 on Windows** queries `schtasks /Query /TN <goat2-pen-...>` for `USERDOMAIN\USERNAME`, with the task name of
   `pen/internal/cli/service_task.go:41-64`. Only the `rust` supervisor asks it, and only for the channel's default
   folder. The default path keeps its launchd/systemd lookup.
9. **No pipe through a Rust leftover.** The supervisor records a Rust daemon it saw on the default path per node folder
   (`report_rust_daemon`), and `open_pen_service` starts no pipe while one is recorded.
10. **CLI.** It was built by a Codex `gpt-6.1-terra` (xhigh) subagent in its own worktree, limited to
    `crates/goat2-pen-cli/**`, then reviewed here and cherry-picked. `identity` waits for P1-B, and so does the D7a home
    check in `up`; every other Go verb answers "not supported by goat2-pen-rust yet", exit 2. `up` without
    `--foreground` exits 2 (D6). `yield` is Rust-only and absent from the usage text.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/a2efe26b` | P1-C lane | this entry and the P1-C files | see the PR (2026-12-18) |

## Verification Proofs

Recorded after the gates ran, on the PR head.

## Open Gaps

1. Daemon half of the switch (the `continue` reply, markers, `impl_unverified` gate, `impl.yield`): P2-A.
2. `identity [--json]` and its T2 scenario, and the D7a refusal in `up`: after P1-B lands.
3. Native Windows run of the `connect` check, the CLI socket client and the task lookup: coordinator item C-2, or a
   native Windows lane machine.

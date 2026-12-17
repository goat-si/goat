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

## Review

Round 1, Codex `gpt-6.3-astra` (high, default tier), read-only on `33b02c18a1`: CHANGES REQUESTED with 5 P1. The
reviewer reproduced findings 1 to 4 against that head. All five P1s are accepted and fixed, each with a regression
test:

1. P1: on the Rust path, an adopted daemon whose probes failed twice fell through to the spawn path, skipping rows 5
   and 6. It now goes back to the switch step (`continue 'run` in the attached loop). Test
   `rust_an_attached_daemon_that_turns_unverified_goes_back_to_the_rules`.
2. P1: after `impl.yield`, a probe timeout, or a Go daemon already answering, led to a competing Go spawn, and a refused
   yield followed by a timeout cleared the pipe pause. Now the default probe tells `Absent` (connect failed: no socket,
   nothing accepts, no channel folder) apart from `Unverified` (no usable answer). Only `Absent` ends the post-yield
   wait as a spawn; a Go answer is attached; the yield and the wait share one grace period. An `Unverified` socket
   where a Rust daemon was seen keeps standby, its pause and its diagnostic. Tests
   `default_an_acknowledged_yield_without_a_gone_socket_stays_in_standby` and
   `default_a_go_daemon_that_answers_after_the_yield_is_attached`.
3. P1: the CLI `yield` drove a daemon in a folder of the other channel. It now runs Go's `state.OpenDir` channel
   rules first, writing nothing: the other channel's default folder, a record naming the other node, and a node
   folder without a record are all refused. Test `yield_refuses_the_other_channels_folders_before_any_socket`.
4. P1: `check_impl` accepted a 65,559-byte status whose LF arrived in the last chunk, and missed bytes queued after a
   line ending on a 4 KiB read. Reads now stop at the cap, and after the LF one non-waiting poll finds any queued
   byte or EOF (a mismatch). Test `the_cap_counts_the_lf_and_queued_bytes_after_a_chunk_boundary_are_a_mismatch`.
5. P1: the standalone `supervisor_config` / `spawn_supervisor` resolved the Rust executable but probed as Go.
   `SupervisorConfig::new` and `ControlSocketProbe::new` now take the process selection. Test
   `the_process_selection_reaches_standalone_configs_and_probes` runs a child test process with `GOAT_PEN_IMPL=rust`.

P2 and P3 were fixed forward:

- The Windows account now comes from the process token through `whoami`, which prints the same `domain\name` that
  `user.Current` gives, lowercased; the task name lowercases it anyway.
- The yield diagnostic is cleared once Go answers or the socket is gone.
- An adopted Rust daemon always reports both versions.
- The oracle builds run `devsrc.sh` through `sh`, use `EXE_SUFFIX` and scrub the host runtime variables.
- `%q` now follows Go's IsPrint. A T2 scenario with U+200B and U+00A0 matches Go on both channels.
- Not fixed: the socket tests stay Unix-only. Native Windows tests wait for C-2 (Open Gaps).

The reviewer also asked for a coordinator decision on scope. The blueprint's P1-C row (`:483`) includes "the Rust-only
`continue`, `impl.yield` and `yield` on the Rust side". This lane ships the client side: the check in every host
path and in the CLI, the `yield` verb, and the wire constants. The daemon side (serving `continue`, the markers, the
`impl_unverified` gate, `impl.yield`) needs a daemon, which first exists in P2-A. It is recorded under Open Gaps for
the coordinator to confirm.

Round 2, same reviewer, read-only on `2d2fdf82dc`: the five round-1 P1s were closed (repros rerun), and three new
P1s were found at their boundaries. All are accepted and fixed:

1. P1: an attached Go daemon, then one Rust status, then a silent socket: the Rust observation was dropped on the
   way back to the switch step, so the silent socket looked absent and a Go child was spawned. The attached probe now
   goes through `pen_node::attached_check`, which records the Rust daemon at once; the next round's silent socket
   stays in standby with the pipe paused. Test `default_a_rust_daemon_seen_once_while_attached_then_silent_is_never_raced`.
2. P1: every folder error counted as absence, so a record changed to the other channel, or made unreadable, after a
   yield led to a spawn. Only a missing socket, a socket nothing accepts on, or a fresh folder (no record and no
   socket) is `Absent` now, on both paths; anything else is `Unverified`. Test `only_proven_absence_is_absent_on_both_paths`.
3. P1: a status of 65,537 bytes, LF included, still passed in the host and in the CLI. The cap now counts the LF in
   both (Go's 64 KiB control line limit). Tests in `control_impl_tests.rs` and the `long` case of
   `tests/control.rs`.

P2 and P3 were fixed forward: the CLI now refuses EOF right after the status (case `eof`), and `%q` uses Go's own
`strconv.IsPrint` tables, generated into `crates/goat2-pen-cli/src/isprint.rs` from the oracle's Go 1.26.4. The T2
scenario now adds U+0378, U+FDD0 and U+F0000, byte-equal on both channels.

Round 3 goes past the two-round default because round 2 still found P1s and the lane's gate requires 0 P0 and 0 P1
from this reviewer, as the Phase 0 blueprint's rounds did.

Round 3, same reviewer, read-only on `d11faf9a78`: APPROVE, 0 P0 and 0 P1. All round-2 repros are closed: on a real
AF_UNIX supervisor and with both CLIs. Fresh homes spawn once under every selection, and the Go tables match Go
1.26.4. One P3 was fixed forward in `a7899be82f`: an unreadable `control.sock` path (a symlink loop) counted as
absence. It now uses `try_exists`, pinned in `only_proven_absence_is_absent_on_both_paths`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/a2efe26b` | P1-C lane | this entry and the P1-C files | code head `a7899be82f`, PR to `goat2` (2026-12-18) |

## Verification Proofs

On code head `a7899be82f` (macOS arm64, Go 1.26.4 for the oracle):

- `cargo test --locked -p goat2-pen-cli -p goat2-mesh -p goat2-host-mesh -p goat2-host-diagnostics` -> 0 failed.
  goat2-pen-cli: lib 3, `tests/control.rs` 3, `tests/oracle.rs` 1. The control tests cover fake Go, Rust, replaced,
  silent, refusing, trailing-bytes, over-cap and closing daemons, `up` without `--foreground`, no daemon, and the
  other channel's folders. The oracle test checks 15 `tests/scenarios/t2.json` scenarios byte-equal against Go
  release and Dev builds of this checkout.
  goat2-mesh 226; goat2-host-mesh 335 (1 ignored, as on the base); goat2-host-diagnostics 86.
- `cargo test --locked -p goat2-host --test pen_supervisor --test pen_supervisor_public --test pen_supervisor_idle
  --test pen_supervisor_default_relays` -> 15 (1 ignored: the child half of the process-isolated selection test, run
  by its parent), 2, 2, 1 passed.
- `cargo test --locked -p goat2-host --lib pen_` -> 40 passed. `pen_supervisor/tests.rs`, `pen_service/tests.rs` and
  `pen_links_tests.rs` are unchanged since `62b313f8f6`.
- `cargo check --locked --workspace --all-targets` -> ok.
- `cargo clippy --locked -p goat2-mesh -p goat2-host-mesh -p goat2-host-diagnostics -p goat2-host -p goat2-pen-cli
  --all-targets -- -D warnings` -> ok.
- `cargo fmt --all -- --check` -> ok; `git diff origin/goat2 --check` -> clean.
- `python3 scripts/check-layers.py --manifests` -> `check-layers: ok, 72 crates, 0 without a layer, 0 layer violations`.
- `pnpm check:ratchets` -> exit 0; `goat2-host-src-lines` 14334 / 14339.
- `node scripts/check-discipline.ts` (base `origin/goat2`) -> `discipline: 0 finding(s)`.
- `git diff --stat 62b313f8f6..a7899be82f` over `Cargo.toml`, `Cargo.lock`, `.github`, `pen`, the other `goat2-pen-*`
  crates, `goat2-mobile-transport`, `goat2-client-ffi`, `apps`, `packages` and the three protected suites -> empty.
- Fail-before evidence for the review fixes: the reviewer reproduced every round-1 and round-2 P1 against the earlier
  heads (`33b02c18a1`, `2d2fdf82dc`) and reran the repros closed on `d11faf9a78`. The tests named under Review pin
  each one.

- CI on `51ea642572` (run 50172967370, `PR Rust tests (opt-in) (core)` on a self-hosted runner) failed in
  `t2_go_oracle`. The cached `target/tmp/pen-oracle/devsrc` was not empty, and `devsrc.sh` refuses a folder it did
  not make. The oracle now copies `pen/` into a fresh `tempfile` folder under `CARGO_TARGET_TMPDIR` for each run and
  removes it after the Dev build. Proof: with that fixed folder pre-filled, the previous `oracle.rs` failed with the
  same `devsrc.sh` message, and the fix passed `cargo test --locked -p goat2-pen-cli --test oracle` twice in a row.

NOT RUN: a native Windows build and run of the `connect` check, the CLI socket client and the `schtasks` lookup. No
native Windows machine is in this lane, and a cross-check of `goat2-pen-cli` for `x86_64-pc-windows-msvc` stopped in
the `ring` and `zstd-sys` C headers before reaching lane code. NOT RUN: the `identity --json` T2 scenario (P1-B).
NOT RUN: a live Rust daemon, which first exists in P2-A, so the daemon half of the contract is exercised only against
fakes. NOT RUN: hosted CI.

## Open Gaps

1. Daemon half of the switch (the `continue` reply, markers, `impl_unverified` gate, `impl.yield`): P2-A, pending the
   coordinator's confirmation of the P1-C row's scope (see Review).
2. `identity [--json]` and its T2 scenario, and the D7a refusal in `up`: after P1-B lands.
3. Native Windows run of the `connect` check, the CLI socket client and the task lookup: coordinator item C-2, or a
   native Windows lane machine.

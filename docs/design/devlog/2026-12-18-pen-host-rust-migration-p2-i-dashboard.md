# Pen host Rust migration, P2-I: dashboard, ssh-config and host keys

## Goal

Lane P2-I of [the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) ("Phase 2", P2-I row and the
"Control ops by phase" table: `dashboard`, `dashboard-stop`). It ports the local management page, the host keys a node
publishes, the `known_hosts` it writes and the `ssh-config` verb into `crates/goat2-pen-node/src/dashboard/`, and the
`dashboard` and `ssh-config` verbs of `goat2-pen-cli`. It attaches through P2-A's `Lane` / `Install` as
`DashboardLane`. Class C4 (a loopback HTTP server with bearer sessions, signed mesh records, files under `~/.ssh`, two
control ops, CLI output).

## Baseline and audit evidence

Baseline: `goat2` at `bc2c9baf403` (#6306, P2-F), 2026-12-18.

- Go server: `pen/internal/daemon/dashboard.go` (one-time token in the URL fragment, `dashboard.html` 0600, bearer
  sessions capped at 16, HMAC server id, `guard` with Host and Origin checks, 16 connections, 5 s idle, `strictjson`
  bodies of at most 16 KiB, actions through `d.do`); `control.go:518-521` (the two ops).
- Go host keys: `hostkeys.go`, `hostkeys_unix.go`, `hostkeys_windows.go`; the loop and `writeKnownHosts` are started
  from `daemon.go:699-706` and `writeKnownHosts` also runs on every view (`daemon.go:1336`); `OnView` is
  `refreshSSHConfig` (`pen/internal/cli/common.go:193`).
- Go CLI: `pen/internal/cli/dashboard.go`, `browser_*.go`, `sshconfig.go`, `sshconfig_unix.go`, `sshconfig_windows.go`.
- Rust (P2-A): lane ops run only on a verified connection of a node that has not failed closed
  (`crates/goat2-pen-node/src/control/registry.rs`); `Core::admit` closes registered handles on the fail-closed state
  and on shutdown (`runtime/hub.rs`); the registry is private to the control server, so a lane cannot run another
  lane's op in process.
- Rust (P2-B): `Membership::refresh_presence` exists and is only reachable through `MembershipLane::node()`
  (`membership/node.rs:293-313`); nothing called it before this lane.

## Files

| File | Ports |
|---|---|
| `dashboard/mod.rs` | `DashboardLane`, `DashboardOptions` (`HostKeyGlob`, `SSHUser`, `KnownHosts`, `HostKeysEvery`, `OnView`), `openDashboard`, `stopDashboard`, `checkHostKeys`, `noteHostKeys`, `writeKnownHosts`, the two ops and the lane task |
| `dashboard/server.rs` | `startDashboard`, `guard`, routes, `authed`, `writeJSON`, `jsonError`, `capListener` / `capConn`, `ServeMux` 404/405 |
| `dashboard/session.rs` | `mint`, `expire`, `exchange`, `serverID`, `redirectPage`, `DashboardReply` |
| `dashboard/api.rs` | `decodeBody`, `run`, the session, state and action handlers, `NormalizeFingerprint` |
| `dashboard/state.rs` | `DashState`, `dashState`, `accountEmail`, `events`, `ApproveQuestion` |
| `dashboard/loopback.rs` | the `d.do` call, through this node's own control socket |
| `dashboard/assets.rs` | `dashboardFiles` by `include_str!` of `pen/internal/daemon/dashboard/*`, `dashCommand` |
| `dashboard/hostkeys.rs` | `ReadHostKeys`, the fixes, `LoginUser`, `localAccountName`, `known_hosts` text and write |
| `dashboard/sshconfig.rs` | `sshConfigText`, `proxyPrefix`, `quoteArg`, write, install, uninstall, `refreshSSHConfig`, `knownHostsPath` |
| `dashboard/verbs.rs` | `RunSSHConfig` and `RunDashboard` after their flags (output and daemon call passed in) |
| `dashboard/gopath.rs` | `filepath.Match`, `Glob`, `Clean`, `Dir`, `Join`, and Go's errno text |
| `goat2-pen-cli/src/verbs/{dashboard,ssh_config}.rs` | the flags, the checked daemon call, the browser helper |

Every file is under 650 lines. One line outside the lane's files, approved by the coordinator: the
`crates/goat2-pen-cli/src/verbs/dashboard.rs` entry in `scripts/lib/os-side-effect-allowlist.ts`, beside Go's three
browser helpers (`OS-LAUNCH`, "a command the person typed").

## Decisions

1. **Actions run through this node's own control socket.** Go's handlers call `d.do` in process. P2-A's op registry
   is private to the control server, so the dashboard sends each op line to `control.sock` after the switch
   contract's `{"op":"status","continue":true}` check (only a Rust daemon passes), and answers the op's line, or 409
   with its `error`. Every op therefore meets P2-A's gates: a failed-closed node refuses it, and an op no installed
   lane serves answers `unknown op` (today `approve` and `deny`, which are P2-G's, and `relays` until P2-C's lane is
   installed). The revoke answer is spliced from the op's bytes so its `results` keep Go's member order.
2. **The server is registered with `Core::admit`** (keep always true). The D7a fail-closed state and the daemon's
   stop close it at once; afterwards no dashboard opens again (`the daemon is stopping`). Closing happens in one
   critical section with `open` (Go's `dashMu`): the server stops accepting, every session and its token end and
   the redirect file goes before a new dashboard can mint, and the closed server is kept until its port and
   connections are gone. `dashboard-stop`, from any number of callers, answers only after every closed server is
   gone (a shared completion flag); the lane task waits the same way on stop.
3. **Timeouts.** hyper's header read timeout runs while a kept-alive connection waits for its next request, so it is
   Go's `IdleTimeout` and `ReadHeaderTimeout` at once (both 5 s in Go). The body has 10 s. Go's 90 s
   `WriteTimeout` is a write deadline set when each request's headers are read (`deadline_io.rs`): every socket
   write, flush or shutdown after it fails, so a client that stops reading cannot hold a slot. A connection past the
   16th is closed unread; a slot frees before its socket closes.
4. **Hooks for other lanes' state.** The state answer starts a presence sync through `DashboardOptions::presence`
   (P2-B's `refresh_presence`) and lists pending requests through `DashboardOptions::pending` (P2-G's book; empty
   until then, and D7a refuses a home with pending requests anyway). The integrator wires both when it adds
   `daemon.install(&DashboardLane::new(DashboardOptions::from_env(channel)?.presence(...)))` to `up` after the
   membership lane; this lane does not edit `up.rs`.
5. **A new hostkeys record is pushed with op `push`** through the same socket, as Go's `checkHostKeys` calls `pushAll`
   (P2-F leaves its addrs record to P2-B's sync instead).
6. **The verbs' logic lives in the node** (`dashboard::verbs`), so the node's tests can diff it against the Go
   binary; the CLI files keep the flags, the checked daemon call and the browser helper. Flag parsing errors are the
   shared `Flags` of P1-C.
7. **No `.expect` or regex at run time.** The command rewrite is a hand-written matcher held to Go's pattern by a
   test that runs the regex over both channels' files; the server id is RFC 2104 HMAC over `sha2`, held to the
   `hmac` crate by a test.
8. **Windows login name** comes from `USERDOMAIN`, `USERNAME` and `COMPUTERNAME` (Go reads the process token and
   `GetComputerNameW`); `GOAT2_PEN_SSH_USER` still overrides it.
9. **`ApproveQuestion` and `NormalizeFingerprint`** are delegated to P2-G by P2-A (`runtime/mod.rs:14-16`) and P2-G
   has not landed, so the dashboard keeps its own copies; the integrator can fold them into `account` later.
10. **No ssh config that cannot connect.** `goat2-pen-rust pipe` opens no sessions until P2-D's opener is wired
    (`goat2-pen-cli/src/verbs/pipe.rs` `session_opener` returns none). Until then `ssh-config --write` and
    `--install` are refused before anything is written (printing and `--uninstall` work as in Go), and
    `DashboardOptions::from_env` leaves the daemon's ssh config refresh off, because a refresh would point an
    installed config, Go's included, at the Rust `pipe`. The integrator sets `PIPE_OPENS_SESSIONS` in
    `verbs/ssh_config.rs` and adds `.ssh_config(SshEnv::from_env(channel)?)` in the change that wires the opener.
11. **Hardening beyond Go, from review round 1.** The `--install` backup is a new private file renamed over the old
    one, so a backup that is a symlink or hard link is replaced, never written through (Go's `os.WriteFile` follows
    it, `sshconfig.go:281-288`). A `GOAT2_PEN_SSH_DIR`, `GOAT2_PEN_HOME` or home folder whose name is not UTF-8 is
    refused before `ssh-config` writes (never read as unset, which would send the edits to `~/.ssh`); the daemon's
    `known_hosts` path takes the OS name as it is. The loopback reads at most 64 KiB for the implementation check.
12. **One lexical join, from review round 2.** The daemon's `known_hosts` (`hostkeys::known_hosts_in`) joins
    `GOAT2_PEN_SSH_DIR` lexically as Go's `filepath.Join` and the config's `UserKnownHostsFile` do, so
    `SSH_DIR=<a>/link/..` names `<a>/known_hosts` on both sides and never a file beside the symlink's target (the
    test failed with the raw join before the fix: `a/link/../known_hosts`). `gopath::clean` keeps a Windows drive or
    UNC share whole, so `..` never leaves a root; after a drive without a root (`C:..\pins`) the `..` stays, as in
    Go and the ssh config, on both sides (the narrow re-check after round 2 found that case; Windows-only unit test,
    NOT RUN here).

## Verification (head of this branch, macOS arm64)

- `cargo test --locked -p goat2-pen-node -p goat2-pen-cli`: 36 test binaries, 234 passed, 0 failed.
- New tests: `tests/p2i_dashboard.rs` (10: token, guard and refusals that close, Go's body checks, actions through
  the socket with and without the serving lane, state shape and hooks, server id and logout, a request on the 17th
  connection left unanswered and the idle timeout, `dashboard-stop` including two at once and a reopened link that
  survives, fail-closed and daemon stop with the drain awaited, link expiry by clock and timer); `tests/p2i_go.rs`
  (the ops, 23 requests before a session, the served files whole, the state, 14 action bodies, invite, logout and
  stop, against a live Go daemon on a copy of the same home); `tests/p2i_sshconfig_go.rs` (9 scenarios of print,
  write, install below v1's Include, install again, through a symlink, uninstall; no mesh and a broken mesh; exit
  code, stdout, stderr and every file compared with the Go binary); `tests/p2i_hostkeys.rs` (Go and Rust sign the
  same keys and login, report the same `hostKeysError`, write byte-equal `known_hosts` and the same refreshed ssh
  config; an invalid `SSH_USER` refuses the start), plus the Rust-only backup symlink and non-UTF-8 tests;
  `verbs/dashboard/tests.rs` in the CLI (every message of the `dashboard` verb against an in-process daemon); unit
  tests in `assets`, `session`, `api`, `gopath`, `hostkeys` and `deadline_io` (a write the reader never takes fails
  at the deadline, under a paused clock).
- `cargo clippy --locked -p goat2-pen-node -p goat2-pen-cli --all-targets -- -D warnings`: clean.
- `cargo fmt --all -- --check`, `scripts/check-layers.py` (cargo metadata and `--manifests`: 73 crates, 0
  violations), `node scripts/check-discipline.ts origin/goat2` (0 findings), `git diff --check`: clean.
- `pnpm check:ratchets`: exit 0 (`rust-file-lines-over-1000` 133 / 134, `rust-production-unwrap-expect`
  1943 / 1943, `unlocked-spawns-and-pipes` 0 / 0, `os-side-effect-apis` 0 / 0). The first run found two `.expect`,
  two unguarded spawns and one `OS-LAUNCH`, fixed by Decision 7, `spawn_guard::spawn_locked` and the approved
  allowlist entry.

NOT RUN: the dashboard in a real browser (the page's own JavaScript is Go's file, served byte for byte and covered by
Go's tests). NOT RUN: Windows build and tests (`cargo check --target x86_64-pc-windows-msvc` stops in ring's C build
on macOS without MSVC headers; the `cfg(windows)` paths were read by hand and the C-2 Windows job is the check).
NOT RUN: a Dev-channel Go oracle (Dev names are covered by unit tests). NOT RUN: `approve` / `deny` through the page
against a serving lane (P2-G not landed; they answer `unknown op`).

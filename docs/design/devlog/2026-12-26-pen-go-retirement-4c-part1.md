# Go Pen retirement, Phase 4c Part 1: the Rust command line and assets stand alone

## Goal

Close the parts of the [Phase 4c checklist](./2026-12-23-rust-pen-default-go-fallback.md) that must land before `pen/` can be deleted, and that
do not need the Go test helpers replaced: the gaps it lists in the command line of `goat2-pen-rust`, and every Rust source that embeds a file from
`pen/internal/` or `pen/install/`. `pen/` and the `Pen (Go)` jobs stay until Part 3.

Class C4: it changes when a machine's OS service is installed or replaced, and what the host may end on Windows. Base `origin/goat2` at
`2b747c0bf5`.

## What changed

1. **`relay check`** (`crates/goat2-pen-cli/src/verbs/relay/check.rs`) is ported from `pen/internal/cli/relaycheck.go`: `/healthz`, the days left on the
   certificate, one check node per machine in `relay-check/`, its hold, and 64 KiB each way. It shares Go's flag package with `relay serve`
   (`relay/goflag.rs`, which now reads durations).
2. **`join` and `login` start the node in the background.** `up` without `--foreground` is now one function (`up::start`) that all three verbs run, so
   the copies `login` kept of it are gone. `join` without a daemon joins by itself (`goat2_pen_node::wiring::join_by_token`).
3. **A service needs no `GOAT_PEN_IMPL=rust`.** `up_guard` refuses only a start without a service beside another program's service, which would
   start that program on the node again. A running Go daemon is still never driven or replaced from the command line.
4. **Windows: a Go daemon that no service runs is replaced.** The host ends the process the node names, if it runs this channel's
   `goat2-pen.exe`. This closes open gap 1 of the Phase 4b entry.
5. **Assets.** The dashboard's files are in `crates/goat2-pen-node/src/dashboard/assets/` and the relay lists in
   `crates/goat2-pen-proto/src/pen/relays/`. `goat2-host-mesh` reads them through `compiled_relays` instead of a parser of its own.
6. **Tests.** The template comparison with `pen/install/` and the `pathrace.go` text check are gone. The host's service names are checked against
   `goat2_pen_proto::tokens::service::CONTROL_SERVICES`, the list the Rust node dials by.

## Decisions

- **A start that would be refused is refused before the join.** Go joins first and finds out when it starts the daemon. An invite admits one machine
  once, so `join` and `login` ask first, before the sign-in and before anything of the node is written.
  `login` asks again after the sign-in, right before the join.
- **Terminating on Windows.** Go's `stop` request would end the daemon more gently, but it writes the `down` marker, and a host that stops between the
  request and removing the marker would leave the node down for good. Task Scheduler's `/End`, which the host already uses, ends a daemon in the
  same way. Windows reuses process ids soon, so the host notes the process's program and creation time, asks the node again which process it is,
  and ends only that same process.
- **The room isolation test moved to `crates/goat2-pen-cli/tests/relay_entitlement_room.rs`.** It has nothing of the host in it, and a dependency of
  `goat2-host` on the relay crate would make every relay change build and test the host crates, which
  `scripts/ci-select-rust-crates.test.py` guards against.
- **Two copies until Part 3.** Two Go tests (`rustcopy_test.go`, `dashboard_rustcopy_test.go`) fail when Go's copy and Rust's differ. They go with `pen/`.
- **`catch_up_node` still leaves a stale Go daemon alone on Windows.** It runs only when Go is selected and cannot tell there whether a logon task owns
  the daemon.

## Differences from Go

- `relay check` does not follow a redirect of `/healthz` and reports its status as a failure. System errors keep Rust's words.
- A join without a daemon that passes its two minutes says `the join did not finish in time`.

## Verification

Linux x86_64, rustc 1.95.0, Go 1.26.11. Code head `48a6462ea5`. The commit that adds this section changes only this file and the checklist.

- `cargo test -p goat2-pen-cli -p goat2-pen-node -p goat2-pen-proto -p goat2-host-mesh`: 1334 passed, 0 failed, 5 ignored.
- `cargo clippy --all-targets -- -D warnings` for those four crates, for Linux and for `x86_64-pc-windows-msvc`. The Windows run checks types and
  lints only, with a stub in place of the C compiler.
- `cargo test -p goat2-host --test seam_contracts`: 3 passed. `cargo check --all-targets` of the four crates also passed with `pen/internal` and
  `pen/install` moved away.
- `cargo fmt`, `check-discipline` (0 findings), `check-ratchets`, `check-layers`, `ci-select-rust-crates.test.py`, `git diff --check` and the two new Go tests.
- By hand: 19 `relay check` command lines on Go and Rust against a Go and a Rust relay. Output and exit codes matched, apart from the words of
  network errors.

Before the change, the three `join` tests in `background_start.rs` failed and `relay check` exited 2. The Windows part has no such run.

Independent review by `gpt-6.1-terra` (xhigh), two rounds. Round 1 found two P1 and two P2, round 2 one P2 and no P0 or P1. All are fixed. The fix
for the last P2 (`48a6462ea5`) was not reviewed again.

NOT RUN: anything on Windows or macOS, so ending a real Go daemon on Windows and its new Windows tests are unproven.
NOT RUN: a real launchd, systemd or Task Scheduler. Service starts are tested with a fake system.
NOT RUN: the other `goat2-host` tests and the workspace suite.

## Open

- `goat2-pen-rust ls --watch --until-revoked` still exits 2 (`crates/goat2-pen-cli/src/verbs/ls.rs:40`). Go has it (`pen/internal/cli/ls.go:216`). It was not on the
  checklist and is now, because it must be ported before `pen/` goes.
- Part 2 replaces the Go login service, relay and phone helpers the Rust tests run. Part 3 deletes `pen/`, its CI jobs and the `setup-go` steps. The
  comment beside `setup-go` in `.github/workflows/ci.yml` still names `seam_contracts`, which no longer needs Go.

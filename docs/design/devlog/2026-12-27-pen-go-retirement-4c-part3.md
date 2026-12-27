# Pen Go retirement, Phase 4c Part 3: the Go node is deleted

Part 3 of the [Phase 4c checklist](./2026-12-23-rust-pen-default-go-fallback.md#phase-4c-checklist). [Part 1](./2026-12-26-pen-go-retirement-4c-part1.md)
ported what only Go did, [Part 2](./2026-12-26-pen-go-retirement-4c-part2-tests.md) took Go out of the Rust tests. This part deletes the Go
source, its CI jobs and build steps, the switch and the fallback.

Class C4: what a release ships, and how a machine that still runs a Go daemon is updated. Base `7ec6721dc39cb0ce1a1beba62518e0583594abd4`
(Part 2) with `goat2` at `2d0452f744` merged in for Part 1.

## Two release conditions are open

The checklist asks for these before the deletion. Nothing in the repository can prove them, so their boxes stay open and the owner decides before merging.

- Two releases on the Rust default without use of the opt-out or the fallback, and the owner's sign-off.
- Release and dev relays that run `goat2-pen-relay` for two releases.

After this change a machine cannot go back to Go by a setting. The way back is an older GOAT version.

## What changed

| Layer | Before | Now |
|---|---|---|
| Node binary | Go `goat2-pen` and Rust `goat2-pen-rust` | `goat2-pen-rust`, and `goat2-pen` as a copy of it |
| Host lookup and dial (`goat2-mesh`, `goat2-host-mesh`) | a selector, a handshake check before each request | `goat2-pen-rust` beside the host, one plain request |
| Supervisor | falls back to Go after failed starts | starts Rust again and names the failure in diagnostics |
| A running or installed Go node | adopted or replaced, by the selected program | moved to Rust, or used as it is when the host cannot move it |
| Settings and status | `penImpl`, `GOAT_PEN_IMPL`, a Labs switch | gone; an old `penImpl` in `settings.json` is read and dropped |
| Diagnostics | `penNode` and `penImpl` | one `pen` problem |
| CLI | `ls --until-revoked` exits 2 | ported |
| Release packaging | two builds | one build, written under both names |
| Pen-only installers | `install.sh` (Go, signed sums), `install-rust.sh` (sums only) | `install.sh` and `install.ps1` install Rust; the shell one checks the signature |
| CI | `Pen (Go)`, `PR Pen (Go)`, a golden vector step | gone, with the `pen` lane and the `ci:pen` label |
| Release gates | six required jobs | five |

## Decisions

- **`goat2-pen` is a copy, not a link.** Every updater and installer up to 0.1.0 refuses a server archive whose `goat2-pen` is missing or not a
  regular file. The packagers write it from `goat2-pen-rust`. The verifiers refuse a server archive, or a Linux or Windows desktop bundle, where the
  two differ. In the macOS app both are signed on their own, so only signature and version are compared there.
- **A service names `goat2-pen-rust`.** The host and the command line tell a Go service from ours by the program's name. `goat2-pen up` from the
  copy therefore starts, and registers, the `goat2-pen-rust` beside it (`dashboard/sshconfig.rs` `exe_path`).
- **A Go daemon keeps running when it cannot be moved** (a service manager the host does not change, a stop that failed, a missing
  `goat2-pen-rust`). The host attaches to it and says so in diagnostics, so an update never cuts a machine off.
- **`pen/` stays as a folder** for the frozen contract, vectors and state fixtures, the installers and the relay unit. The installers stay because
  every invite prints a line that downloads `install.sh`.
- **`goat2-pen down` stops a Go node.** The command is the Rust program now, so without this a Go daemon the host cannot move could not be stopped
  by any command. `down` and then `up` moves such a node by hand, and every other verb says so. `down` no longer refuses a Go service.
- **A service whose arguments someone changed is never stopped.** The host starts its own node beside it only while nothing answers.
- **A published Pen version never changes.** `pen/scripts/build.sh` moves the whole version folder into place, then the installers, and refuses
  a version that exists.
- **An unusable socket no longer stops Pen for good.** Without a service, a socket that gives no usable answer is waited for six probe intervals
  (30 seconds), then the host starts its own node. A daemon that still lives holds `daemon.lock`, which refuses a second one. A node the person stopped
  is probed at the idle cadence. The old Rust path did neither, and only the tests on the Go path covered it.
- **SignPath still signs both names.** Its artifact configuration lives outside the repository and lists both files. The packager takes
  the signed `goat2-pen-rust.exe` for both.
- **The Go rules in `scripts/lib/ratchet-windows-spawns.ts` and `scripts/lib/os-side-effects.ts` stay.** They cost nothing without Go files.
- **Golden node ids.** Go was Pen's only reader of `pen-node-id.json`. `goat2-pen-proto` now checks its own `valid_node_id` against it. Every other
  vector file already had a Rust reader.

## Removed

Counted against the merge commit `f61a729eac` when the deletion was committed.

| | Lines deleted | Lines added |
|---|---|---|
| Go files (525) | 153,158 | 0 |
| `pen/` in all, Go files included | 156,871 | 125 |
| `crates/` | 5,410 | 1,259 |
| `.github/` | 283 | 32 |
| `packages/`, `apps/`, `scripts/` | 1,435 | 256 |
| Everything | about 164,000 | about 1,800 |

CI jobs: `pen` (`Pen (Go)`, full suite) and `pr-pen` (`PR Pen (Go) (opt-in)`). Steps: 12 `actions/setup-go` (7 in `ci.yml`, 3 in `goat2-release.yml`, 2 in
`goat2-windows-release.yml`), 3 Go Pen builds, the golden vector check and the Windows Go tool check. Dependabot no longer has a Go ecosystem.

## Differences for people

- No Pen-only installer for Macs with an Intel processor. GOAT itself has no Intel macOS build either.
- No standalone Dev installer. `cargo build -p goat2-pen-cli --bin goat2-dev-pen-rust` makes the Dev program.
- `THIRD-PARTY-NOTICES.txt` no longer lists Go modules.

## Verification

Linux x86_64, rustc 1.95.0, Node 26.12.1. A stub `go` that logs its call and exits 127 was first on `PATH` for every Rust test. It was never called.

@@RESULTS@@

Failed before the fix and passes after: `an_unusable_socket_without_a_service_does_not_keep_the_node_down`, the standby test in
`pen_supervisor_idle.rs`, and the installer and publishing tests in `pen-install-trust.test.ts`.

Known failures that are not from this change: the `ko` and `ru` cases of `scripts/pairing-route-labels.test.ts` fail the same way on the merge commit.

NOT RUN: anything on Windows or macOS. That covers `install.ps1` and its harness, the Windows and macOS packaging, signing, and moving a real Go daemon.
NOT RUN: a release workflow, a real launchd, systemd or Task Scheduler, and an update from a released GOAT version that runs a Go daemon.
NOT RUN: 14 web browser test files (this machine has no Chromium), native mobile builds, the paired-device run and the workspace suite.

## Open

- Settings › Developer showed which Pen program ran and why it fell back. That row went with `host_status.penImpl`. The reason is now only in
  `host.diagnostics` (`pen`) and the host log. Showing it on screen again needs a new field in a host frame.

# Pen SSH files stay with the Pen home that owns them

## Goal

A `goat2-pen` node on a temporary or otherwise non-default Pen home, and any `goat2-host` (a test host included) on a
non-default data folder, never creates, changes or removes the person's `~/.ssh/goat2-pen/config` and
`~/.ssh/goat2-pen/known_hosts`. The default nodes (`~/.goat2/pen`, `~/.goat2-dev/pen`) and an explicit
`GOAT2_PEN_SSH_DIR` work as before. Work class C4 (tests and scratch nodes overwrote user data that live SSH depends on).

## Baseline & Audit Evidence

Base `goat2` at `5d436fff9c891914eb7f4c45f5a9cfe1660405ef`, 2026-12-22.

- Reported (owner, 2026-12-22 12:23 KST): `cargo test --locked -p goat2-host` on a developer Mac with an installed
  `goat2-pen` started that real binary with `GOAT2_PEN_HOME` in a test's temporary folder and the owner's `HOME`. It
  rewrote the owner's `~/.ssh/goat2-pen/config` and `known_hosts` for the one-node test mesh, and live SSH and
  OpenCodex Remote Link tunnels to three machines broke.
- Read from code at the base:
  - `goat2-host` starts a managed Pen for every data folder with no Pen node yet, test folders included
    (`crates/goat2-host/src/server.rs:629`, `crates/goat2-host/src/pen_service.rs:63`), finding the binary beside the
    executable, on `PATH`, then in `~/.local/bin` (`crates/goat2-host-mesh/src/pen_links/transport.rs:14`).
  - The child gets `GOAT2_PEN_HOME` and inherits everything else (`crates/goat2-host/src/pen_supervisor/process.rs:26`).
  - Without `GOAT2_PEN_SSH_DIR` the Go daemon writes `$HOME/.ssh/goat2-pen/known_hosts` on every view
    (`pen/internal/daemon/daemon.go:523`, `pen/internal/daemon/hostkeys.go:138`) and rewrites an existing
    `$HOME/.ssh/goat2-pen/config` (`pen/internal/cli/sshconfig.go:99`), whatever its Pen home is.
  - The Rust Pen has the same defect (`crates/goat2-pen-node/src/dashboard/mod.rs:116`,
    `crates/goat2-pen-node/src/dashboard/sshconfig.rs:61`). The owner's brief did not name it.
  - `ssh-config --uninstall` with a temporary Pen home would also remove the real Include line and config.
  - `GOAT2_PEN_HOSTKEYS` selects which sshd public keys a node publishes. It does not choose where `known_hosts` goes,
    so `GOAT2_PEN_SSH_DIR` is the isolating variable (`pen/internal/cli/common.go:153`). A Dev build reads
    `GOAT2_DEV_PEN_SSH_DIR`.
  - Every integration test of a crate that dev-depends on `goat2-host-testkit` must link it
    (`crates/goat2-host-testkit/tests/links.rs`), and the testkit already isolates git before `main`.

## Decisions

1. **One placement rule**, the same in Go (`pen/internal/state`) and Rust (`crates/goat2-pen-store/src/dirs.rs`):
   1. `GOAT2_PEN_SSH_DIR` set: that folder, with `known_hosts` directly in it (unchanged).
   2. The Pen home is this channel's default folder under the user's home, compared through symlinks and, on macOS and
      Windows, without case: `~/.ssh` (unchanged).
   3. The Pen home is inside the user's home and that home is itself strictly inside a temporary folder (installer checks
      and tests with a scratch `HOME`): that scratch `~/.ssh` (unchanged).
   4. Any other Pen home: `<pen home>/ssh`, with `known_hosts` directly in it. The daemon writes nothing under `~/.ssh`.
2. **`ssh-config` is a person's command, so a persistent custom Pen home may still use it.** It writes
   `~/.ssh/goat2-pen/config` as before and points `UserKnownHostsFile` at `<pen home>/ssh/known_hosts`, the file that
   node's daemon now writes. The daemon no longer refreshes that config, and the command says so. For a Pen home in a
   temporary folder, `--write`, `--install` and `--uninstall` exit 1 before touching anything and name
   `GOAT2_PEN_SSH_DIR`. Printing the config stays allowed.
3. **Temporary folder** means strictly inside `os.TempDir()` / `std::env::temp_dir()`, or on Unix `/tmp`, `/var/tmp` or
   `/var/folders`, symlinks resolved on both sides. A root folder as `TMPDIR` is ignored.
4. **The host always sets `GOAT2_PEN_SSH_DIR=<pen home>/ssh` for a non-default Pen home, at the one place it spawns Pen**,
   so an already installed older `goat2-pen` is safe too. It sets it last, over an inherited value and over `extra_env`,
   as it already does with `GOAT2_PEN_HOME`: a value inherited from the person's shell could name their real folder. For
   the default Pen home it sets nothing. The rule lives in `goat2-mesh` (`goat2-host` has a source line ratchet) with
   its own comparison through symlinks and case, because `pen_node_owner.rs` `default_home` compares text only and
   calling a symlinked `~/.goat2` non-default would move a production node's `known_hosts`. Service detection keeps
   using `default_home` unchanged.
5. **Tests never start the machine's own Pen.** `GOAT2_MANAGED_PEN=off` makes the host start no managed Pen. The testkit
   sets it before `main`, together with a scratch `GOAT2_PEN_SSH_DIR` and `GOAT2_PEN_HOSTKEYS=none` for both channels, so
   child `goat2-host` processes inherit all of it. Tests that inject their own fake Pen do not go through the switch.

## Plan (files)

| Layer | Files |
|---|---|
| Go rule and guard | `pen/internal/state/sshfiles.go` (new), `pen/internal/daemon/{daemon,hostkeys}.go`, `pen/internal/cli/{common,sshconfig}.go` |
| Rust Pen, same rule | `crates/goat2-pen-store/src/dirs.rs`, `crates/goat2-pen-node/src/dashboard/{mod,hostkeys,sshconfig,verbs}.rs`, `crates/goat2-pen-cli/src/verbs/ssh_config.rs` |
| Host | `crates/goat2-mesh/src/pen/{home,ssh_dir}.rs`, `crates/goat2-host/src/pen_supervisor/process.rs`, `crates/goat2-host/src/pen_service.rs` |
| Test harness | `crates/goat2-host-testkit/src/lib.rs` |
| Docs | `pen/README.md`, `pen/protocol/CONTRACT.md` |

Regression tests, each seen failing on the base first:

- Go: a real daemon (`goat2-pen up --foreground` as a child) on a temporary Pen home with another `HOME` that already has
  both files leaves their bytes and modification times alone and writes `<pen home>/ssh/known_hosts`. The default home,
  also when named in `GOAT2_PEN_HOME`, still writes `~/.ssh/goat2-pen`. `daemon.New` alone follows the rule.
  `ssh-config --write/--install/--uninstall` from a temporary home are refused and change nothing.
- Rust Pen: the same placement table and refusals.
- Host: a fake Pen that writes where an unguarded Pen would, started by the supervisor and by a real `goat2-host` process,
  leaves the `HOME` files alone on a scratch data folder, and gets no `GOAT2_PEN_SSH_DIR` for the default folder.
- Testkit: the variables are set before `main`, and a test host started in-process starts no Pen found on `PATH`.

Each placement and refusal test covers the release and the Dev names. macOS and Windows case folding is a unit test on the
comparison itself, since it depends on the build target.

Plan audit, round 1 (gpt-6.1-terra, high): GO-WITH-FIXES, four P1 and one P2.

| Finding | Disposition |
|---|---|
| P1 inherited `GOAT2_PEN_SSH_DIR` could reach a test host's Pen | Accepted: decision 4 forces the isolated folder. |
| P1 installer and Add Machine `join` paths pass only `GOAT2_PEN_HOME` | Rebutted. These use the default data folder unless told otherwise (`crates/goat2-host-service/src/ssh/host_prepare/remote.rs:672`), so setting the variable there always would move the default node's files. `join` starts the daemon through `RunUp` (`pen/internal/cli/join.go:75`), so decision 1 in the binary covers a custom folder, and the installer runs the Pen from the archive it just installed (`scripts/install-goat2-server.sh:685`). Residual: an older Pen found on `PATH` with a custom data folder, until it is updated. |
| P1 text comparison of the default home | Accepted for the new rule (decision 4). Service detection is older behaviour and stays. |
| P1 no runnable commands | Accepted: below. |
| P2 Dev channel cases | Accepted: above. |

## Commands

Every command ran with a scratch `HOME`, no installed `goat2-pen` on `PATH` and no inherited `GOAT2_*` variables.

```sh
(cd pen && go test ./internal/state ./internal/cli ./internal/daemon -run 'SSHFiles|TemporaryHome|TheDefaultNodeKeeps')
(cd pen && go vet ./... && go test ./... && GO=go scripts/installcheck.sh)
cargo test --locked -p goat2-pen-store -p goat2-pen-node -p goat2-pen-cli
cargo test --locked -p goat2-mesh pen::
cargo test --locked -p goat2-host-testkit
cargo test --locked -p goat2-host --test pen_ssh_isolation --test pen_supervisor --test pen_supervisor_public \
  --test pen_supervisor_default_relays --test board_mcp --test machine_identity_ws --test fleet_work --test stop_cli
cargo test --locked -p goat2-host --lib pen_
cargo fmt --check && pnpm check:ratchets
```

Red on the base: `TestANodeOnATemporaryHomeNeverTouchesTheOwnersSSHFiles`,
`TestSSHConfigFromATemporaryHomeRefusesToChangeTheOwnersFiles` (three flags) and
`TestADaemonOnATemporaryHomeKeepsItsOwnKnownHosts` failed as intended, while the default home and explicit folder tests
passed. The Rust tests get the same base run before their fix.

## Out of scope

Repairing files that were already overwritten (the default node rewrites them on its next view), GOAT v1 Pen, and
removing the managed Pen from scratch app runs (they get an isolated folder).

## Verification & CI

In progress.

## Remaining Work

In progress.

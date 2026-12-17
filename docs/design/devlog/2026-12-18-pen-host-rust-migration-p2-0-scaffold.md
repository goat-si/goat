# Pen host Rust migration, P2-0: scaffold for lanes P2-A to P2-I

## Goal

Land the one shared PR that the Phase 2 lanes build on, as the `P2-0` section of
[the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) ("Phase 2") describes. It adds the
`goat2-pen-node` crate (layer 3) with one folder per lane and every dependency the lanes need, so `Cargo.lock`
changes once; splits the `goat2-pen-cli` verb dispatch into one file per verb; and maps the Go daemon to the new crate
in the CI selector. It adds no daemon behaviour: every CLI verb answers exactly as before. Once it merges, P2-A to
P2-I branch from `goat2` and work in disjoint files.

Class: C3 (shared manifests, lockfile, layer rules and the CI selector; no protocol or runtime behaviour).

## Baseline & Audit Evidence

Baseline: `goat2` at `d4f84aa894` (#6269, L2-D-wire), 2026-12-18; P1-0 to P1-E are all merged.

- Observed: every third-party crate the node manifest names is already in `Cargo.lock` at the version it requests
  (through the Phase 1 crates or the host), so the lockfile diff is the new `goat2-pen-node` `[[package]]` entry and
  one `goat2-pen-node` line in `goat2-pen-cli`'s dependency list (37 added lines, no other line changed).
- Observed: the Go daemon's non-test files (`pen/internal/daemon/*.go`) import, outside the standard library and the
  pen packages, only `golang.org/x/sys/windows` and `github.com/coder/websocket`; standard-library needs that map to
  crates are `net/http` (dashboard server; account, entitlement, code join, forgets and revocation clients),
  `crypto/hmac` (`services.go`, `dashboard.go`), `regexp` (`clientops.go`, `dashboard.go`) and the Windows calls of
  `awake_windows.go` (`QueryUnbiasedInterruptTime`), `hidewindow_windows.go` (`CREATE_NO_WINDOW`) and
  `hostkeys_windows.go` (computer name).
- Observed: `goat2-pen-cli` already depended on `goat2-pen-store` (P1-0), so this PR adds only `goat2-pen-node`.
- Observed: `crates/goat2-pen-cli/src/verbs.rs` refused every verb except `version`, `help`, `yield` and
  `up` without `--foreground` with `pen: <verb> is not supported by goat2-pen-rust yet` and exit 2.

## Decisions

- **Crate and layer** (blueprint "Target architecture"): `goat2-pen-node`, layer 3, in `[workspace.dependencies]`
  of the root `Cargo.toml`; membership comes from the `crates/*` glob. It depends on `goat2-pen-proto`,
  `goat2-pen-store`, `goat2-pen-net` and `goat2-pen-discovery`, never on `goat2-host*` (D10) or `quinn`. It
  dev-depends on `goat2-engine-api` for `scrub_host_runtime_env`, because its live tests start Go children.
- **Third-party dependencies**, all already locked: `base64`, `bytes`, `futures-util`, `hmac`, `sha2`,
  `subtle` (PENSVC/1, the dashboard session, constant-time compares); `hyper` (client, server, http1),
  `hyper-util`, `http-body-util`, `rustls` and `tokio-rustls` with `tls12` (as in `goat2-pen-net`),
  `webpki-roots` 0.26 (the dashboard server and the HTTPS clients); `rand`, `regex`, `serde`, `serde_json`,
  `socket2` (AF_UNIX control socket on every OS, as `goat2-pen-cli`), `thiserror`, `tokio`, `tracing`, `url`,
  `zeroize`; `libc` on Unix; `windows-sys` on Windows with `Win32_Foundation`, `Win32_Networking_WinSock`,
  `Win32_Security`, `Win32_Security_Authorization` (control socket DACL), `Win32_System_SystemInformation`,
  `Win32_System_Threading` and `Win32_System_WindowsProgramming`. HTTP goes through hyper, the stack
  `goat2-pen-net` already uses, rather than `reqwest`.
- **Node folders** (P2-0 owns `lib.rs` and the manifest until it merges; then the P2-A integrator). Each folder starts
  as a `mod.rs` that holds only a doc comment naming its lane, the Go files it ports and its scope; the lane adds its
  files there and declares them in that `mod.rs`. Every non-test Go daemon file has exactly one owner:

  | Folder | Lane | Go sources (`pen/internal/daemon/`) |
  |---|---|---|
  | `runtime/` | P2-A | `daemon.go`, `logcap.go`, `awake_unix.go`, `awake_windows.go` |
  | `control/` | P2-A | `control.go`, `snapshot.go` |
  | `membership/` | P2-B | `ops.go`, `push.go`, `presence.go`, `versions.go`, `outgoing.go`; `shared.go` install and login commands, `CompromisedNextSteps` |
  | `links/` | P2-C | `reach.go`, `relayrecovery.go`, `uplink_renew.go`, `wake.go`; `shared.go` relay list rules |
  | `sessions/` | P2-D | `accept.go`, `race.go`, `sessionmeter.go`, `traffic.go` |
  | `services/` | P2-E | `services.go`, `servicedial.go`, `holder.go`, `clientops.go`, `identityline.go` |
  | `discovery/` | P2-F | `direct.go`, `addrs.go`, `directaddrs.go`, `lanaddrs.go`, `lanadvice.go`, `serve.go`, `mdns.go`, `hidewindow_*.go` |
  | `account/` | P2-G | `account.go`, `account_join.go`, `account_qr.go`, `boundinvite.go`, `codejoin.go`, `codejoin_relay.go`, `entitlement_refresh.go`, `forgets.go`, `lockout.go`, `login_flight.go`, `pending.go`, `signout.go`, `vouch.go`, `wallsleep.go`; `shared.go` pending matching |
  | `clients/` | P2-H | `clients.go`, `phoneslots.go`, `phone_account_admit.go`, `account_room_key.go`, `owner_lineage.go`, `revocation.go`, `temp_web.go` |
  | `dashboard/` | P2-I | `dashboard.go`, `dashboard/*` (by `include_str!`), `hostkeys.go`, `hostkeys_unix.go`, `hostkeys_windows.go` |

  The blueprint's table names the main files; the rest (`outgoing.go`, `identityline.go`, `lanadvice.go`,
  `lockout.go`, `wallsleep.go`, `logcap.go`, `awake_*.go`, `hidewindow_*.go`, `shared.go`) went to the lane whose
  code calls them (`grep` of each symbol over `pen/internal/daemon` and `pen/internal/cli`).
- **CLI verb files.** `src/verbs.rs` moved to `src/verbs/mod.rs` (`git mv`). It keeps `version`, `help`, `yield`,
  the PQ flag handling and the unknown-command answer, and dispatches every other verb to its own file through one
  `Invocation { channel, verb, args }`. Each verb file holds an owner doc and a `run` that returns the old answer
  (`unsupported`, same text, exit 2); `up.rs` keeps the D6 refusal of `up` without `--foreground` first. Owners:
  `up`, `down`, `ls`, `identity` (P2-A; `identity` is the P1-C open gap); `invite`, `join`, `revoke` (with
  `resolve.go`), `leave` (P2-B); `relay/mod.rs` (P2-C: add, rm, ls, download; P3-0 adds `relay/serve.rs` and
  `relay/check.rs`); `pipe`, `forward`, `service` (P2-E); `login`, `logout`, `lock`, `approve`, `deny`,
  `account` (P2-G); `dashboard`, `ssh_config` (P2-I). `verbs/mod.rs` belongs to the P2-A integrator, so a lane
  ports a verb by editing only its own file.
- **CI mapping** (`scripts/ci-select-rust-crates.py`): `pen/internal/daemon/` (which includes the dashboard assets
  the node embeds) and `pen/internal/relayserver/` add `goat2-pen-node`, the same precedent as `goat2-pen-net`,
  whose tests also run a Go relay and daemon. Every path keeps every crate it selected before. `crates/goat2-pen-node/`
  needs no entry: the selector owns crate folders from the manifests, and its only reverse dependency is
  `goat2-pen-cli`. The crate lands in the `core` test shard (`scripts/ci-rust-tests.sh` `family()`).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/c7183531` | P2-0 scaffold thread | this entry, `goat2-pen-node`, the CLI verb files, root manifest and lock, the CI selector | see PR (2026-12-18) |

## Verification Proofs

On the P2-0 branch, base `d4f84aa894` (the PR carries the exact head):

- `cargo fmt --all --check` -> exit 0.
- `cargo check --locked -p goat2-pen-node -p goat2-pen-cli --all-targets` and
  `cargo clippy --locked -p goat2-pen-node -p goat2-pen-cli --all-targets -- -D warnings` -> exit 0, no warnings.
- `cargo test --locked -p goat2-pen-node -p goat2-pen-cli` -> exit 0: `goat2-pen-cli` lib 3, `tests/control.rs` 3,
  `tests/oracle.rs` `t2_go_oracle ... ok` (Go 1.27.4 oracle built from this checkout); `goat2-pen-node` 0 tests.
- Verb behaviour unchanged: the base binaries (built from `d4f84aa894`) and the head binaries, run for 28 argument
  lists (every verb, `up` with and without `--foreground`, `relay` subverbs, `version`, `help`, an unknown verb,
  `--require-pq down`) on both channels with an empty scratch `HOME` -> 56 comparisons, 0 differences in stdout,
  stderr and exit code (the binaries themselves differ); the scratch home stayed empty.
- `python3 scripts/check-layers.py --manifests` and `cargo metadata --format-version 1 --no-deps --locked |
  python3 scripts/check-layers.py` -> `check-layers: ok, 73 crates, 0 without a layer, 0 layer violations` (both).
- `python3 scripts/ci-select-rust-crates.test.py` (Python 3.12: the machine's `python3` 3.9 has no `tomllib`) -> 33
  tests OK. With the selector change reverted, the new cases fail (5 failures: relayserver, daemon `control.go`,
  `pending.go`, `dashboard/app.js`, and the core shard plan of a daemon change).
- `cargo tree --locked -p goat2-pen-node -e normal,build,dev` and `-e all` -> no `goat2-host` and no `quinn`; the same
  for `goat2-pen-cli`. `cargo tree --locked --target <t> -p goat2-pen-node -e features` resolves with no `quinn` for
  `x86_64-pc-windows-msvc`, `aarch64-apple-darwin` and `x86_64-unknown-linux-gnu`; `rustls feature "tls12"` is in
  the node's normal graph.
- `cargo tree --locked --workspace -e features -i quinn` against the base: the only added lines name
  `goat2-pen-node`, under the `goat2-mobile-transport` package node that Cargo's feature unification shares
  workspace-wide (the effect P1-0 recorded); no other line changes.
- `git diff --cached --stat Cargo.lock` -> 37 added lines: the `goat2-pen-node` package and its line in
  `goat2-pen-cli`.
- `pnpm check:ratchets` -> exit 0, `rust-file-lines-over-1000` 132 / 134 (largest new `.rs` file 118 lines).
  `git diff --check` -> clean. `node scripts/check-discipline.ts` on the commit: in the PR body.

NOT RUN: a native Windows or Linux build of `goat2-pen-node` (macOS only here; the stubs hold no code, and the
target-specific dependencies resolve). NOT RUN: `ci:rust-test` and `ci:rust-full` (labels are the coordinator's call
for this PR).

## Review

Pending: Codex `gpt-6.3-astra` (high, default tier).

## Open Gaps

1. Dispatch P2-A first (daemon struct, event bus, control framing), then P2-B to P2-F; X-1 runs beside this PR
   (coordinator).
2. A new dependency after P2-0 is a coordinator-approved exception: the lane that gets it merges `goat2` and
   regenerates the lock in its own PR (as after P1-0).
3. `pen/internal/logintest/` does not select `goat2-pen-node`. When P2-G adds node tests that run the Go
   `logintest` service, that lane maps the path in `scripts/ci-select-rust-crates.py`.

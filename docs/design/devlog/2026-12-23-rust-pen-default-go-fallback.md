# Rust Pen by default, with a fallback to Go

## Goal

Phase 4b of the [Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) and the
[Go retirement plan](./2026-12-19-pen-go-retirement-phase4-plan.md). Rust `goat2-pen-rust` becomes the Pen 2 node every host
runs, for new and existing users. A host where it cannot run moves to Go `goat2-pen` by itself and says why. The Settings
switch turns into an opt-out that lasts until Phase 4c deletes `pen/`.

Class C4: it moves existing users' OS services and node state to another implementation. Base `origin/goat2` at `b21d0672ec`.

## Decision needed from the owner at merge

The written entry criteria for Phase 4b are not met. They ask for four weeks of Phase 4a dogfood on all three systems and
14 days of green conformance runs. Phase 4a landed between 2026-12-19 and 2026-12-21. This change follows the owner's direct
instruction to flip the default for the next release, and the fallback limits what a Rust defect can cost. Merging it means
accepting that trade.

The plan also proposed shipping Rust bytes under the name `goat2-pen`. This change keeps both file names, so the Go fallback, the
installed Go command line tool and rollback to an older release all keep working.

## Go and Rust compared

Read against the base. "Differs" rows were fixed here or are listed under open gaps.

| Area | Go | Rust | Result |
|---|---|---|---|
| `up` flags and environment | `pen/internal/cli/up.go:26` | `crates/goat2-pen-cli/src/verbs/up.rs:50` | Equal for the host's spawn arguments and every service definition |
| Service templates | `pen/install/` | `crates/goat2-pen-cli/install/` | Equal, pinned by a test |
| Installing a service from the command line | `pen/internal/cli/service.go:228` | `verbs/os_service/mod.rs:258` | Differs. `goat2-pen-rust up` still needs `GOAT_PEN_IMPL=rust` (4c) |
| Background start from `join` and `login` | `join.go:72`, `login.go` | `verbs/join.rs:73`, `verbs/login.rs:756` | Missing in Rust. No effect while the installed command is Go's (4c) |
| `relay check` | `relaycheck.go:34` | `verbs/relay/check.rs` | Missing in Rust (4c) |
| launchd, systemd, Task Scheduler handover | `service.go`, `service_task.go` | `crates/goat2-host-mesh/src/pen_node_owner.rs` | Works both ways. A Rust service with a missing program was waited for forever (fixed) |
| Update of a running older node | `pen_supervisor/external.rs` `catch_up_node` | `pen_node_switch.rs` | Services were covered. A Rust daemon without a service stayed old (fixed) |
| Launchers in `~/.local/bin` | `cliShim.ts`, `update/publish.rs` | server updater only | The desktop app now links `goat2-pen-rust` too, so a service survives a moved or replaced app |
| Files in `~/.goat2/pen` | `pen/internal/state`, `mesh`, `daemon` | `goat2-pen-store`, `goat2-pen-node` | Same names and fields. Both ignore unknown fields and drop them on rewrite |
| Locks, `down` and `left` markers | `state.go:261`, `daemon.go:501` | `lock.rs`, `dirs.rs:21` | Equal |
| Control socket operations | `daemon/control.go:258` | `control/registry.rs` and lanes | Same set. Rust refused every state change from the Go command line tool (fixed) |
| `status`, `ls` | `control.go:594` | `control/status.rs` | Rust adds `impl` |
| Device push revocation | `account.go:2566` | `account/local/logout.rs:74` | Equal. Both sign `pen-push/1 unregister` |
| Push versions 1 to 3 | `relayserver/push_http.go`, `push_sealed.go` | `goat2-pen-relay/src/extensions/push` | All present. The host signs `pen-push/3` itself, so the daemon choice does not change it |
| `daemon.log` | `logcap.go` | `runtime/logcap.rs` | Equal, 4 MiB cap |
| Shutdown | `daemon.go:661` | `runtime/daemon.rs:169` | Equal exit codes. Rust bounds its drain at 5 s |

The comparison was made by reading code. The tests under Verification cover the parts named there.

## Defects found and fixed

1. **The installed Go command could not change anything on a Rust daemon.** Until this change a Rust daemon answered
   `pen impl: unverified client` to `goat2-pen invite`, `join`, `revoke`, `leave` and `down`, because Go's client does not make the
   implementation check. The blueprint limited that rule to the time before the default flips. It is lifted in
   `crates/goat2-pen-node/src/control/server.rs`, which also covers Go tools that people installed on their own and no update
   replaces. A host on Go still recognises a Rust daemon by the `impl` marker in its replies.
2. **A Rust service whose program is gone was waited for forever.** The host now points it at its own copy at once.
3. **An older Rust daemon that no service runs was never updated.** It now yields once per host process and the bundled one starts.
4. **A daemon in step with the host was reported as a problem.** With Rust as the default that would have put a warning in every
   user's diagnostics. The note is now reported only when the versions differ.
5. **A failed swap could leave a machine without Pen.** The independent review found three cases, and the fallback would have made
   them automatic. (a) After a rollback to Go that failed, a Rust service that came up late was told to stop and nothing took its
   place. The host now stops that service and runs Go as its own child. (b) On Windows the failed Rust task kept running, so the restored Go task
   could not start. The host now ends it and waits for it to go first. (c) If the Go service could not be loaded again, the host
   waited for it forever. After a fallback it now waits 6 probes and then runs Go as its own child.
6. **The mobile test host relied on an unset variable meaning Go.** `scripts/mobile-paired-e2e.ts` now passes its choice both ways.

## How a host chooses

1. `GOAT_PEN_IMPL`, when set, decides. `rust` never falls back.
2. `penImpl: "go"` in `settings.json` opts out, and is now written to the file.
3. Everything else is Rust. An explicit `"rust"` from the opt-in time still reads, and is dropped at the next write because it is
   the default.

An older release reads a file without `penImpl` as Go, so a rollback returns to Go.

Someone who turned Rust on and then off again has no `penImpl` in the file, because Go was not written before. They cannot be told
apart from someone who never chose, so they move to Rust.

## Fallback to Go

| Reason (`fallbackReason`) | When |
|---|---|
| `binaryMissing` | No executable `goat2-pen-rust` at start, or it disappears while a Go daemon runs |
| `startFailed` | The host's child fails 3 times in a row, a daemon goes away 3 times soon after starting, or nothing usable answers in 6 probes (30 s) |
| `swapFailed` | Moving the installed service failed (the host tries to put the old definition back), or the running Go daemon is not the host's to replace |

- The move happens at most once per host process and only from Rust to Go. The next start tries Rust again.
- The supervisor, service task, member links and Raft dialer start again on Go. The OpenCodex child link picks its Pen when it is
  restored after host start. One already running keeps the Rust program until it restarts.
- A node the person stopped (`down` or `left`) never counts as a failure.
- Without a Go executable, a Rust that does not start is tried again as before.
- With `GOAT2_MANAGED_PEN=off` the host follows a Go daemon that the person runs.
- The reason is in `host_status.penImpl` (`fallbackReason`, `fallbackDetail`, sent to the local UI only), in the host diagnostics as
  `penImpl.problem` for as long as Go runs in Rust's place, and as a warning in `host.jsonl`.

`active` says `go` and `source` keeps saying what had selected Rust. A new `source` value would have been refused by readers that know
only the three old ones.

## Settings

The switch is on for everyone who never touched it. Off opts out to Go, and the text says a later update removes Go. A fallback
shows its reason, the host's own words and a button to Settings diagnostics. That page now names the running Pen and repeats a
problem. The text it copies leaves the host's words out, because they can name file paths. On a host from before this change, a
missing setting still shows as Go. The row says nothing while Rust runs normally. Text in all nine languages.

## Verification

VERIFICATION_PLACEHOLDER

## Open gaps

1. On Windows the host cannot stop a Go daemon that no service runs (`pen_supervisor/probe.rs` `stop_external`). It falls back and stays
   on Go while that daemon runs.
2. A service with extra arguments, or a GOAT that runs from an AppImage or a mounted disk image, is not rewritten. It stays on Go with
   `swapFailed`.
3. If the swap of a service fails at every start, Pen is interrupted for up to about 20 s at each host start before Go is back.
4. When the host had to run Go as its own child although a service is installed, Pen stops when GOAT quits. The stopped Rust service
   starts again at the next login. A GOAT started before that waits about 30 s and falls back again.
5. If the Go service could not be loaded again and the person then switches to Go in Settings, the host waits for that service as
   it always did, probably until the next login.
6. If a person points the service back at Go with `goat2-pen up` while the host runs, the host follows Go until its next start.
7. `install-goat2-server.{sh,ps1}` do not create `goat2-pen-rust` in `~/.local/bin`. The server updater does at the first update, and
   its cleanup keeps every version a service names.

## Phase 4c checklist

Counted in this tree: 511 `.go` files and 35 Rust files that run `go`.

- [ ] Two releases on the Rust default without use of the opt-out or a fallback, and the owner's sign-off.
- [ ] Release and dev relays run `goat2-pen-relay` for two releases (`relay serve` is ported, the live relay is unchanged).
- [ ] Port `relay check` (`crates/goat2-pen-cli/src/verbs/relay/check.rs` still exits 2).
- [ ] Start the daemon from `join` and `login` in `goat2-pen-rust`.
- [ ] Remove the `GOAT_PEN_IMPL=rust` condition for installing a service (`os_service/mod.rs` `up_guard`).
- [ ] Ship Rust as `goat2-pen`, or keep `goat2-pen` as a link to it, so installed commands and scripts keep working.
- [ ] Replace a Go daemon without a service on Windows (open gap 1).
- [ ] Move `pen/internal/daemon/dashboard/*` next to `crates/goat2-pen-node/src/dashboard/assets.rs`.
- [ ] Move `pen/internal/relays/{release,dev}.txt`, read by `goat2-pen-proto/src/pen/wire.rs:665` and `goat2-host-mesh/src/phones.rs:392`.
- [ ] Drop the template comparison with `pen/install/` in `os_service/tests.rs:23`.
- [ ] Replace the `pathrace.go` source check and the issuer isolation test in `crates/goat2-host/tests/seam_contracts.rs`.
- [ ] Replace the Go login service, relay and phone helpers that the 35 Rust files run. Prove it with a full run without `go` installed.
- [ ] Freeze `pen/protocol/`, `pen/conformance-vectors/*.json` and their state fixtures. They stay.
- [ ] Move the `Pen (Go)` check out of the release gates first (`goat2-release.yml:314,319`, `scripts/goat2-release.ts:22`,
      `scripts/release/promotion-verify.ts:35`), then delete the `pen` and `pr-pen` jobs and the `setup-go` steps.
- [ ] Remove `build-pen.sh` from `goat2-release.yml` (612, 1317), `goat2-windows-release.yml` (665), `build-dev-app.sh` and
      `build-goat2-server-archive.sh`, and `goat2-pen` from the archive and signing lists.
- [ ] Remove the switch, the fallback, `penImpl`, `GOAT_PEN_IMPL` and the Go half of the supervisor. Keep reading `penImpl` from old files.

Done since the plan was written: accounts, clients and dashboard lanes, `relay serve`, the service lifecycle, packaging in every bundle, the Settings
switch and the mobile test's Rust mode.


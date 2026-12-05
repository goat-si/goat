# Lane goat2_fleet_health

Branch family `goat2_fleet_health*`, GOAT-managed worktree on a cloud Linux lane VM (4 cores, 15 GB). Class C3;
contracts and mesh slices C4. Rows come from the lane brief; this file holds one verdict per row and the lane's
evidence. The backlog files themselves are not edited by this lane.

Machine notes: on 2026-12-04 `scripts/disk-preflight.sh` first refused heavy builds on the lane VM (39 GB free); an
owner-approved cleanup by another thread freed it (118 GB, later 214 GB). `goat2-host-core` test binaries do not link
on that VM (`rust-lld: unable to find library -lstdc++`: libstdc++ is in GCC's own folder, which lld does not search
there), so those tests ran on a larger Linux lane machine.

## Rows and verdicts

| Row | What | Verdict |
|---|---|---|
| `docs/backlog/P1.md:8` | scoped merge gate memory (host-test OOM kills on 48/64 GB Macs) | FIXED, landed `dcc325d4ab7` (`goat2_fleet_health_gate`, Desk B train of one). The gate exports `CARGO_BUILD_JOBS` = RAM GB / 4, at most one per core, and `RUST_TEST_THREADS` = min(4, cores), replacing the caller's values. Red-first fixture with a fake cargo (4 failures before). Measured on a 16-core, 30 GB Linux lane machine at goat2 `24362a9515`: since the PART_HOT split the `goat2-host` lib binary holds 119 tests and peaks at 0.52 GB (default threads), 0.69 GB (4), 0.66 GB (8), so test threads no longer drive memory there; the scoped gate for a `goat2-host-ws` change still tests `goat2-host-ws`, `goat2-host` and `goat2-parity`, and build jobs are what the budget now caps |
| `docs/backlog/P1.md:20` | local Nightly lacks the bundled Ed25519 release public key | FIXED, landed `f3f0aeb3fca` (Desk A train of one): `goat2_fleet_health_release_key` @ `749dd26f2` commits `apps/desktop/resources/release-public-key.pem` (DER SHA-256 `34d5c0d985a1c0a0...`; verifies `SHA256SUMS.sig` of `goat2-v0.1.0-nightly.20261204.1`) and makes `scripts/build-dev-app.sh` refuse Nightly/Stable before `pnpm install` without an Ed25519 PEM key (red-first cases in `scripts/test-dev-app-signing-preflight.sh`). Light-check P2s fixed; the key also verifies Nightly `.8`'s `SHA256SUMS.sig`. Sent after the coordinator's go once Nightly .8 was published |
| `docs/backlog/MERGE_BACKLOG.md:128` | kache `0 B` and incremental builds on cloud lane VMs | FIXED. Root cause: no cargo config named kache, and the dev profile was incremental. The owner/coordinator added `[build] rustc-wrapper = "kache"` on every cloud lane VM (2026-12-04). Landed: starting a stopped kache daemon (`5efa100163f`, Desk B train B1); refusing hosts whose cargo does not run rustc through kache or builds incrementally, with root `[profile.dev] incremental = false` (`5a95544c2d`, Desk A train 24). Follow-up READY at Desk A: `goat2_fleet_health_ci_skip` @ `d03f3283bd7` makes the check (and the server archive script's preflight) skip only on a GitHub Actions runner or an explicit opt-out, since GOAT agent shells export `CI` and the check was silently skipped on every lane run; every cloud lane VM passes the stricter check. The refusal checks the wrapper, incremental, the daemon and the kache version; `auto_recover_min_free_bytes` only has to be set (owner sizes it per machine) |
| `docs/backlog/MERGE_BACKLOG.md:129` | GOAT-managed worktrees cannot be swept on headless hosts | FIXED, landed `934be8ef4ac` (Desk B train B1): `scripts/sweep-lane.sh` takes `~/.goat2*/worktrees/<project>/goat2_<lane>-<id>` and removes through the worktree's own repository (only `~/Developer/goat` or `~/Developer/goat2`); `goat2_fleet_health_fresh` makes it count a commit as pushed when it is on any origin head, and `goat2_fleet_health_sweep_ls` (landed `54716b79f71`) makes that check a fixed three git calls (one `ls-remote`, one `cat-file --batch-check`, one `rev-list`) instead of two per origin head, which did not finish in 20 minutes for 549 heads on a loaded lane VM. `goat2_fleet_health_sweep_repo` (landed `c2f32fcf2be`) also takes a goat checkout outside `~/Developer` whose origin is the goat repository, with the same clean, pushed and protected-name rules. `worktree.remove` keeps GOAT 1's rule that the repository is a registered project's (GOAT 1 `WorktreeInventoryService.ts:388-406`), so the host side is N/A |
| `docs/backlog/P1.md:236` | worker model route lost after reboot | FIXED, landed `04d048cd73` (contract and host side, Desk A train 25). Contract `goat2_fleet_health_contracts` @ `92ac383b9` (`host_status.providerRoutes`, full review APPROVE). Host side `goat2_fleet_health_routes` (Codex route from its probe, 2 s TCP check in the background after each probe and every minute, the minute tick also starts the first probes on a headless host, host status, mesh `PeerHostStatus`, `host.status` metrics): review round 2 APPROVE @ `0edc89b4d`, P2 fixed forward at `bb385b036`. The worker setup checklist is outside goat2: draft below, sent to the coordinator |
| `docs/backlog/P1.md:239` | isolate and reap Pen test nodes | N/A after audit: a scratch data dir's Pen node is `<data>/pen` (`crates/goat2-host-peer/src/pen.rs:26-35`), the supervisor starts only for an initialized node (`crates/goat2-host/src/pen_service.rs:164-189`), and the installed-service check applies only to the real `~/.goat2/pen` (`crates/goat2-host/src/pen_supervisor.rs:540-548`). Detached real-host e2e specs kill the process group; the others kill the host, whose stdio children end on EOF. N9's own fix landed with N9 (`c572fddade`) |
| `docs/prd/catchup/P1.md:44` | P1-03.1 fenced Child sync (mesh) | FIXED, READY at Desk A: contract `goat2_fleet_health_childsync_contracts` (full review APPROVE) and host `goat2_fleet_health_childsync` (full review r2 APPROVE), stacked. The Home syncs itself with `--local-only` and asks each Child over Pen for a fenced sync bound to its link (design below) |
| `docs/prd/catchup/P1.md:47` | P1-03.4 hub diagnostics and revocation (mesh) | IN PROGRESS: audit done (table below). Fixed: #3761 `goat2_fleet_health_invite_error` and #3148 `goat2_fleet_health_phone_revoke`, both READY at Desk A. Mobile-only #3584/#3516 and owner decisions #3609/#3618 are with the coordinator |
| `docs/prd/catchup/P1.md:50` | P1-03.7 host memory budgets and SSH/storage/search perf | (a) N/A as written: its source, GOAT 1 PR #4088, was closed unmerged (coordinator: no contract slice). (b) N/A: GOAT 2 keeps no SSH sessions to reconnect; its only SSH code is one-shot host preparation (`crates/goat2-host-service/src/ssh/host_prepare.rs`: BatchMode install, then waits for `/health`), and remote machines are reached over Pen, so GOAT 1 #4044's reconnect storm has no counterpart. (c) the 12 perf invariants: split into a later lane of their own (coordinator, 2026-12-04) |

Coordinator additions: the Pen relay owner-slot deflake (`ownerslot_test.go:318`, 2/50 red under load before, 200/200
after) landed `d4c79081302` (Desk A train 24); ops scripts take their rules from origin/goat2 and `sweep-lane.sh`
counts any origin head as pushed: landed `2acf2f42f95` (`goat2_fleet_health_fresh`, Desk B train B3).
`pnpm check:ratchets` runs the `scripts/lib` tests (`node --test`), so the lane-merge gate and CI fail on a broken
ratchet fixture (red-first: a broken fixture passed the old gate): landed `a67af01e933` (`goat2_fleet_health_libtests`,
Desk B).

## Worker setup checklist (draft for the coordinator; the checklist lives outside goat2)

Lines to add for every worker machine whose providers route through a local model proxy (P1.md:236):

1. Install the model proxy so that it starts at boot and is restarted when it exits, by whatever starts services on
   that machine. Cloud VMs without systemd (no init system manages services, so neither a systemd unit nor
   `loginctl enable-linger` helps there): the VM's own boot hook (its startup script or an `@reboot` cron entry)
   starting the proxy under a small supervisor loop that restarts it. Linux with systemd: a user unit with
   `Restart=on-failure` plus `loginctl enable-linger <user>`, or a system unit. macOS: a launchd agent with
   `RunAtLoad` and `KeepAlive`. Never a shell started by hand or from an agent's terminal.
2. Point the provider at it the same way after every reboot: Codex's `openai_base_url` (or a `model_providers`
   entry) in the Codex config that the GOAT host reads, not a variable exported in an interactive shell.
3. Reboot once and check: `host.status` for that machine lists the instance under `providerRoutes` with state `ok`.
   `unreachable` names the `host:port` that refused; `unknown` means the route is not a URL the host can check.
4. After a proxy restart, wait one minute: the host checks every known route each minute and `host.status` turns
   `ok` without a provider refresh.

## P1-03.4 audit (docs/prd/catchup/P1.md:47)

Read-only audit of every item at goat2 `e06aba1c636` against GOAT 1 `origin/dev` `905c3e48af9`. GOAT 2 has no hub, no linked
hosts by URL, no disposable machines and no hub move: membership runs through Pen, which proves each peer's identity.

| Item | Verdict | GOAT 2 evidence or slice |
|---|---|---|
| #3761 Add-server failure hides the reason | FIXED: `goat2_fleet_health_invite_error` (READY at Desk A) | Add a machine replaced Pen's invite refusal with a guess (`crates/goat2-host-core/src/ssh_connect.rs`); now Pen's reason, redacted and one line |
| #3762 linked address serves another server | N/A | peers are dialed by Pen node key; `mesh_hello` refuses another machine as an identity error (`crates/goat2-host-peer/src/hello.rs`) |
| #3148 forward after authority ends | FIXED: `goat2_fleet_health_phone_revoke` (READY at Desk A) | a phone's remote writes re-read its authority right before sending (`caller_authority`) |
| #3584 refused device credential recovery copy | FIXED, landed `aa838a1822c` (`goat2_fleet_health_phone_removed`, light check r2 APPROVE): Pen's 4401 means either 'this phone is no longer listed' or 'GOAT has no Pen registration right now' (quit, crash, update, restart), and the phone cannot tell them apart. So a 4401 stays a transient failure that rechecks every 30 s, and it names both causes with the pairing hint; it recovers without pairing once GOAT registers again. A definitive 'removed, pair again' state needs Pen to answer 'no registration' with another code (a Pen contract change, proposed to the coordinator). The 'What to try' step still reads 'Make sure GOAT is running' (verbatim lift `connection/diagnosis.ts`, no seam), recorded for the mobile lane: in `steps()`, hop `server` with this failure adds `If GOAT is running on <machine>, open Settings > Machines there and pair this phone again.` | `packages/v1/client-runtime/src/goat2/session.ts` |
| #3516 connected before settings arrive | DESIGN, recorded for the mobile lane (PART9 M-A/M-B; coordinator 2026-12-05) | `presentation.ts` is v1's, unchanged |
| #3609 rotate the desktop secret while open | DECIDED, out of this lane as a P2 backlog row (coordinator 2026-12-05): the ui_token rotates in place (CLI and Settings), the old token stops working at once, and the desktop re-reads it on its next auth failure | today the ui_token rotates only when the host restarts |
| #3618 running MCP calls at session expiry | DECIDED, out of this lane as a P2 backlog row (coordinator 2026-12-05): outside-client MCP reads and long waits are cut at revoke and at expiry (fail closed, as writes are); a read in flight finishes, the next one is refused | today they are cut neither at revoke nor at expiry |
| #3395, #3142, #3199, #3221, #3314, #3316, #3627, #3635 | N/A | hub pairing scripts, hub approvals, saved environments, disposable machines, hub moves and hub-route labels have no GOAT 2 counterpart |
| #3224, #3591, #3597, #3616, #3622, #3623, #3626 | N/A | no fleet policy sync; revocation signals are watch channels; device changes close at once; no Revoke others; phone removal wakes streams before any Pen wait |

## P1-03.1 design: fenced OpenCodex Child sync (docs/prd/catchup/P1.md:44)

Defect, from source. An OpenCodex link Child that applies a sync restarts its client runtime, and that ends any turn
relayed for it (lidge-jun/opencodex `src/cli/sync-command.ts:105-123`, `restartRuntimeAfterApply`). GOAT 2's
`opencodex_sync` (`crates/goat2-host-service/src/service/fleet_updater.rs:833`) runs plain `ocx sync` on every Child
over SSH (`:2916-2955`). It never checks or holds that machine's work and never binds the sync to the link. A timeout
is reported as a failure, although the sync may still run. GOAT 2 has no hub join or `hub.device_repair`, so
`opencodex_sync` is the only Child sync, and GOAT 1 #3004's repair-rung item (6) is N/A.

The fence lives on the Child. GOAT 2 already updates each machine by itself, under its own hold: `hold_new_work`
(`crates/goat2-host-core/src/auto_update.rs:88-94`) closes admission and answers only when no thread works.
`busy_threads` counts a run waiting for the person, since its `active_run` stays set (`core/mod.rs:1696-1704`).

1. New mesh RPC `PeerRpcBody::OpencodexChildSync { linkId }` (`crates/goat2-host-peer/src/rpc.rs`), served by
   `/mesh/rpc` to an authenticated, unrevoked mesh member. The capability is `opencodexChildSync`, appended to
   `MESH_CAPABILITIES`. A Child without it is never synced: it is deferred with "update GOAT 2 on <machine>".
2. The Child's handler takes `hold_new_work`; no hold means deferred `busy`. Under the hold it runs
   `ocx sync --json --expect-link <linkId>` and drops the hold only after the process ends, including OpenCodex's
   own restart. Exit 5 reads the last stderr line `{"phase":"child_link_mismatch","reason":R}` into a closed enum,
   with `other` for an unknown R, so the reason reaches the person typed and is never reworded.
3. The Home binds each Child to its link. `ocx link status --json` on the Home lists `{id, alias}`. The Child's
   fleet target is the link whose alias is the target's SSH alias. A Child with no such link, or two, is deferred
   `noLink`.
4. A timeout or a lost stream is outcome `unknown`, never "failed, nothing changed": the sync may have run. The
   Home reports it per machine; the next `opencodex_sync` reconciles.
5. Machines reached only over SSH (no GOAT host over Pen) cannot be fenced. They are deferred `notFenced`, with the
   honest manual step: run `ocx sync` there when nothing works on it, which ends running turns.
6. Who may ask: any member of this owner's mesh with remote-dispatch access, as for other mesh RPCs. The Child also
   checks the link itself through `--expect-link`. OpenCodex runs started by hand outside GOAT are not fenced;
   the deferral and result copy says so.

Contract slice (C4, contract-first, full review), additive and backward compatible:
`crates/goat2-contracts/src/fleet_update.rs`
- `OpenCodexChildSyncOutcome`: `synced {modelsLoaded}` | `deferred {reason}` | `linkMismatch {reason}` |
  `unknown {why}` | `failed {message}`.
- `OpenCodexSyncDeferral`: `busy` | `activityUnknown` | `noLink` | `notFenced` | `childTooOld`.
- `ChildLinkMismatchReason`: OpenCodex's reasons plus `other`.
- `OpenCodexSyncResult` gains `deferredHosts` and `unknownHosts`, both serde-default empty.

Host slice (C4): `fleet_updater.rs` (Home: link binding, RPC per Child, outcomes), `goat2-host-core` (RPC
handler under the hold), `goat2-host-peer/src/{rpc.rs,peer.rs}`, and `apps/web/src/host/fleetUpdateRpc.ts`
(read the new fields). Red-first tests:
- a busy Child is synced today; after the fix it is deferred;
- a waiting-for-input run counts as busy;
- exit 5 keeps its typed reason;
- a timeout reports `unknown`;
- a run that asks to start during the sync waits for it.

## Reproductions

### MERGE_BACKLOG.md:128 on this lane's VM (same symptom on every cloud lane VM)

- `kache stats`: Cache `0 B`, 0 entries, while the daemon runs (`kache daemon status --json`: `daemon_running: true`).
- No `~/.cargo/config.toml`, no `.cargo/` in the repo, `RUSTC_WRAPPER` and `CARGO_BUILD_RUSTC_WRAPPER` unset: cargo
  never calls kache.
- `CARGO_INCREMENTAL` unset and the root `[profile.dev]` (`Cargo.toml:124`) does not set `incremental`, so dev
  builds are incremental: `~/Developer/goat2/target/debug/incremental` 16 GB, `~/Developer/goat2_review/target/debug/incremental` 52 GB.
- `scripts/dev-machine-check.sh` still prints `ok, kache 2.4.0 with its daemon and cache settings on <host>` (exit 0):
  it checks kache's own install and settings, never whether cargo uses it (`scripts/dev-machine-check.sh:33-75`).

### P1.md:8

`scripts/lane-merge.sh` runs `cargo clippy` and `cargo test -p <crates>` (lines 205-206) and the whole-workspace
`cargo test --workspace` (lines 191-192) with no `CARGO_BUILD_JOBS` and no `RUST_TEST_THREADS`: cargo builds with one
job per core and each test binary runs one test thread per core, whatever the machine's memory.

### MERGE_BACKLOG.md:129

`worktree.remove` finds its target only among worktrees of registered projects
(`crates/goat2-host-core/src/core/mcp_ops.rs`, "Not a worktree of a GOAT project"), and `scripts/sweep-lane.sh:37`
accepts only `~/Developer/goat2_*`, so a lane worktree under `~/.goat2/worktrees/goat2/` on a host where
`~/Developer/goat2` is not a project can be removed by neither.

## Plan (one slice per row, smallest first)

1. dev-machine-check: refuse when cargo does not wrap rustc with kache or builds incrementally; root `[profile.dev]`
   gets `incremental = false` so the AGENTS.md rule holds without per-machine config. Red-first shell harness with a
   fake kache.
2. lane-merge gate budget: the gate exports `RUST_TEST_THREADS` (default 4) and `CARGO_BUILD_JOBS` (one per 4 GB of
   RAM, at most one per core), overridable with `GOAT2_MERGE_TEST_THREADS` / `GOAT2_MERGE_JOBS`, and prints the budget.
   Red-first: the fixture runs the real gate against a fake cargo that records its environment. Train of one.
3. sweep-lane.sh accepts GOAT-managed worktrees (`~/.goat2*/worktrees/<project>/<branch>-<id>`) with the same clean and
   pushed checks; `worktree.remove` for unregistered projects is assessed against GOAT 1 before any host change.
4. Release key: after Nightly .2 and a message to the coordinator.
5. Later rows: verdict each, fix what is in reach.

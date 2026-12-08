# Machine decommission workflow (#4437)

## Goal
`machine.decommission` retires a remote GOAT 2 machine (a VM being scaled down) in one resumable, receipted
pipeline built on the fleet-wide drain of #4438: drain -> wait for active runs -> remote uninstall/wipe -> Pen 2
leave -> fleet-wide forget -> VM power-off hook. Reachable from MCP, the `goat2 machines decommission` CLI and the
Fleet table's host menu.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `025fedd378` (2026-12-08), with #4438 (`c0e0eac938`) landed.
- Inferred from code at baseline: `machine.forget` only drops this hub's binding (`crates/goat2-host-core/src/core/commands/execute_0_1.rs`
  `ForgetMachine`); nothing stops or uninstalls a remote host, wipes it, or tells Pen it left.
- Inferred: Pen's control socket already has `leave` and `revoke` (subject = the member's `signPub`)
  (`pen/internal/daemon/control.go`, `ops.go`); the host reaches it with `identity::pen_call`.
- Inferred: a process that must outlive the host's own service stop already exists for the server updater
  (`crates/goat2-host-service/src/service/auto_update.rs` `updater_placement`: transient systemd user unit, else own
  process group; systemd's `KillMode=mixed` would kill anything left in the service cgroup).
- GOAT 1 parity: v1 had host drain/cordon only (`packages/v1/contracts/src/agentSurface/entries/host.ts`); no decommission.

## Decisions
- One record per machine on the hub (`<data>/machine-decommissions.json`, contract `MachineDecommissionRecord`): six
  stage receipts (status, detail, reason, attempts, timestamps, data). A call with the same options resumes from
  the first unfinished stage; a finished stage never runs again; other options are refused (`options_changed`).
  Pure stage logic, option checks, wipe guardrails and hook validation live in `goat2-fleet::decommission`.
- Modes: `wait_for_active_runs` (default; the call returns `waiting` and a hub watcher carries on when the last run
  ends, bounded by `waitTimeoutSecs`, default 3600, max 86400), `fail_if_busy`, `interrupt_and_stop` (the machine
  interrupts its own runs before it stops).
- Drain must be fleet-wide: a hub-local fallback (older or unreachable machine) fails the stage
  (`drain_not_fleet_wide`) because the machine itself refuses a teardown while it still accepts work.
- Two new Pen 2 RPCs, `ManageSettings` (full peers only), each behind its own capability so older peers get nothing:
  `MachineDecommission { step: plan | finalize }` (`fleet.machine_decommission/1`) and `MachineForget`
  (`fleet.machine_forget/1`). `plan` is read-only (drain state, active runs, the exact wipe paths, and the teardown
  receipt). `finalize` checks `confirmDeviceId` = its own id, that it no longer accepts placements and (without
  interrupt) has no active run, records `decommission-finalize.json` and answers. Its teardown then removes the
  non-data targets itself (receipts), starts the detached finalizer (`goat2-host decommission-finalize --plan`) for
  the rest and records `handed_off`; a finalizer that cannot start records `failed` and the machine stays in the mesh
  (a retry starts over, as does one a restart cut short). The hub follows the receipt with `plan` (reading it is the
  machine's sign to leave), so `uninstall_wipe` is done only with real receipts (`wipe_partial` when a path was not
  removed). After leaving, the machine writes the finalizer's go file; the finalizer stops/uninstalls the host and
  removes the data folder only once the data folder's store lock proves no host runs on it, and leaves its receipt
  in the temp folder.
- Wipe is off unless asked; only GOAT paths: `worktrees` (`<data>/worktrees`), `caches` (`~/.cache/goat2`),
  `providerAuth` (`~/.codex/auth.json`, `~/.claude/.credentials.json`, `~/.config/gh/hosts.yml`; never SSH keys),
  `goatData` (the data folder; needs uninstall and leaveMesh). Every path is checked on the machine and again in
  the finalizer: absolute, no `.`/`..`, never root, the home folder or above it, inside home or (data folder only) at
  least two folders deep; symbolic links are removed as links, never followed. The data folder is kept when the
  uninstall failed.
- Pen leave: the hub waits (90 s) for the member to leave, else revokes it from its own Pen.
- Forget: every other bound hub gets `MachineForget`; unreachable ones fail the stage (retryable), outdated ones are
  listed; this hub forgets the binding and its own drain entry.
- Power-off: an owner-configured hook in the hub's `decommission-hooks.json` (per machine or default; providers
  cursor-cloud, aws, gcp, fly, tart, local-vm, custom-cmd; absolute program, no shell, placeholders `{nodeId}`,
  `{name}`, `{penNodeId}`; 1-900 s deadline; scrubbed host env; program must be executable and not world-writable).
  Checked before anything starts; a dry run shows the resolved argv. It runs `graceSecs` (default 60, max 600) after
  the machine left the mesh, so the machine's finalizer finishes before its VM stops.
- Confirmation: a real run needs `confirm` equal to the device id or name; an agent's call also needs a person's
  approval of this exact machine and option summary in every runtime mode (gate scope `machine.decommission:<node>:<plan>`,
  no Always allow). `dryRun` needs neither; abort uses the settings.write policy. The Fleet dialog (UI token = the
  person) previews first and enables Decommission only after the device id is typed.
- Abort: a waiting stage fails as aborted; a stage that already started keeps running, its real outcome is recorded
  and nothing after it runs (the answer names it in `startedStage`).
- Wipe paths: besides the lexical guardrails, the parent of every target must resolve to exactly the resolved anchor
  (home, data folder, or the data folder's parent) plus the same names, so a link above a target never redirects it.
- Peer trust (Terra round 1 P1 #1, disputed): `finalize` trusts a full peer (`ManageSettings`) without a separate
  signed approval. A full peer already holds `RemoteUpdate` (installs binaries this machine runs) and `ManageSettings`
  (binary paths) on the target (`crates/goat2-host-peer/src/access.rs` `peer_may`), so it can already run any code
  there; the person approval is the hub's gate. Signed per-plan approvals belong with the signed membership of R-H.
- Review round 2 fixes: a teardown on record answers only the same operation (the hub record's creation time) with
  the same request (`teardown_mismatch` otherwise); a path the machine cannot remove itself fails its teardown before
  the finalizer starts or it leaves (`wipe_incomplete`, a retry starts over); the finalizer holds the data folder's
  store lock while it empties it, unlinks the lock file while still holding it, then removes the folder without
  recursion: anything a newly started host wrote after the lock was released makes that removal fail and is kept.
- Terra verification after round 2: automatic power-off now needs the machine to have left the mesh by itself
  (it does so only after its finalizer started and was released); a machine this hub had to revoke while its
  uninstall or data wipe was asked for stops at `poweroff_hook` with `teardown_unconfirmed` for a person.
- Disputed in round 2: (a) proof that the detached finalizer finished. Once the machine has left the mesh nothing
  reaches the hub from it by construction (the Pen node files are in the data folder and the host is stopped), so the
  stage says which parts are confirmed (its own wipes, the finalizer started, the leave) and lists the rest as
  `unverified`; power-off needs the machine's own leave, waits `graceSecs`, and its detail says the finalizer's
  own end is not observable. A finalizer slower than `graceSecs` can still be cut by the power-off: owner decision
  whether power-off after an unverified data wipe should always wait for a person. (b) a rename or
  link swap between the check and the removal needs a process of the same user rewriting the home folder during the
  wipe, which could delete those paths itself; `std::fs::remove_dir_all` does not follow links inside the tree.
- Mobile: no change (`apps/mobile` is owned by other lanes); the contract fields are new roots and optional, so older
  clients are unaffected. Mobile decommission UI is a follow-up.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_feat_4437_machine_decommission | #4437 lane | contracts, fleet, peer RPC, host-core/service/cli, MCP, web Fleet | see PR (2026-12-08) |

## Verification Proofs
Observed on the branch over merge base `025fedd378` (2026-12-08, Linux VM), final code at `5faf89591e`:
- `cargo test -p goat2-host --test pen_links_two_hosts fleet_decommission`: 12 passed: dry run changes nothing; confirm
  and self guards; waits for B's last run, then B wipes its own paths, starts its finalizer, leaves and A forgets it;
  fail_if_busy then resume without re-draining; abort while waiting; B refuses an undrained, misnamed or different
  teardown and answers a repeat with its first receipt; unreachable B fails the drain then resumes; a member that
  stays is revoked; a finalizer that cannot start fails the stage before B leaves and a retry recovers; a path B
  cannot remove stops its teardown before it leaves; a revoked machine is not powered off automatically; the
  power-off hook's preflight, dry-run argv and real run without a shell; forget over Pen 2 and no self-forget.
- Red first (each guard disabled, its test fails; restored, it passes): hub confirm guard, target not_drained guard,
  finalizer-start failure, teardown_mismatch, own-wipe failure stop, teardown_unconfirmed power-off gate, symlinked
  parent refusal (goat2-fleet), abort keeping a started stage (goat2-fleet).
- `cargo test -p goat2-fleet --lib decommission` 9 passed; `-p goat2-host-service --lib decommission` 3 passed;
  `cargo test -p goat2-contracts` all passed (2 new roots blessed with canonical fixtures).
- `cargo test --no-fail-fast` over goat2-host-core, -peer, -mcp, -mcp-catalog, -service, goat2-fleet, -contracts,
  -host-cli, -host-ws, -engine-claude, -engine-sdk, -engine-acp, -host-api, -host-ports, goat2-host: 3901 passed,
  2 failed: the contracts roundtrip (fixtures for the new roots, fixed in `5faf89591e`, then all contracts tests
  pass) and `restore_setup_race` (loaded-machine flake in untouched code; passes alone, 1/1).
- `cargo clippy --workspace --all-targets --locked -- -D warnings` exit 0 (Linux); `cargo fmt --all --check` clean.
- apps/web: `vitest run src/fleet src/v1/seam/goat2/fleet` 22 files / 145 tests passed; `pnpm typecheck` passed;
  packages/contracts-rs `pnpm typecheck` passed; `node scripts/check-web-i18n.ts` 0 problems;
  `node scripts/mcp-catalog-codegen.ts` in sync; `pnpm check:ratchets` passed (`manual-memo-hooks` 169/169,
  `native-title-tooltips` 49/49); `node scripts/check-discipline.ts 025fedd378 HEAD` 0 findings.
- Terra (gpt-6.1-terra xhigh) round 1: 5 P1 (one disputed: peer trust, accepted by the reviewer), all others fixed;
  round 2: 4 P1, 3 fixed, 1 disputed (path-swap race, accepted as the same-user boundary); verification pass: the
  lock gap (fixed: non-recursive final removal) and power-off on unconfirmed completion (gated on the machine's own
  leave; the residual slow-finalizer case is an owner decision, see Decisions).
NOT RUN: Windows and macOS clippy/tests (no Windows or macOS builder reachable from this VM; cfg-gated test literals
reviewed by hand); a real VM decommission (service uninstall, systemd-run placement, real Pen leave and revoke);
mobile (`apps/mobile` untouched).

## Open Gaps
- Mobile Fleet has no decommission action yet (`apps/mobile` owned by other lanes; follow-up).
- A cloud VM keepalive script that restarts `goat2-host serve` by itself is outside GOAT's service manager; after a
  data wipe it would start an empty host outside the mesh. The provider power-off hook is the way to stop it.
- Fleet-wide forget tombstones: a forgotten machine that rejoins Pen later binds again (by design: it left).

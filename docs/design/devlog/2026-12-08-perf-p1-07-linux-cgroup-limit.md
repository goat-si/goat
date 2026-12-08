# PERF-P1-07: Linux per-agent memory limit (cgroup v2 scope)

## Goal
On a Linux host where the user's systemd manager owns a cgroup v2 tree with the memory controller, each agent
session (ACP, Claude, Codex, the SDK engine helper and Pi) runs inside its own transient `goat2-agent-*.scope`
with `MemoryMax` (and `MemoryHigh`), so one runaway agent or the build tree it starts is OOM-killed inside its
scope instead of pushing the whole host into OOM. Where that is not possible (no systemd user session, containers,
cgroup v1, memory controller not delegated, macOS, Windows) the agent starts exactly as before and host diagnostics
say why.

## Baseline & Audit Evidence
Baseline: origin/goat2 `806ad517298` (2026-12-08).

- Inferred from code: every agent child starts in `ChildProcess::spawn` of
  `crates/goat2-engine-{acp,claude,codex,sdk}/src/process.rs` (`process_group(0)`, spawn under
  `spawn_guard::spawn_locked`, then `setpriority` on the pid). The same `ChildProcess` also runs probes,
  sign-in, text generation and ACP client terminals.
- Inferred from code: the Linux service unit (`crates/goat2-host-service/src/service.rs`) runs the host with
  `KillMode=mixed`, `MemoryLow=1536M`, `Restart=always`; agents shared the service cgroup and died with it.
- Observed on the Linux lane machine (systemd 255, cgroup2fs, user manager delegates `cpu memory pids`):
  `busctl --user call ... StartTransientUnit` with `PIDs` moves a running `sleep` into
  `app.slice/<unit>.scope`; `memory.max`/`memory.high` read the scaled values; `AttachProcessesToUnit` works
  only when the scope has `Delegate=true` ("Process migration not available on non-delegated units" without it);
  `busctl --address=unix:path=$XDG_RUNTIME_DIR/systemd/private` fails ("Invalid request descriptor"), so the
  user bus is used; the scope is collected once its last process exits.
- Plan audit (Terra, gpt-6.1-terra xhigh, round 1 on the first draft): **FAIL**. P1s: (a) a
  `systemd-run --scope` wrapper sits between spawn and the agent's exec, so a per-launch scope failure, or an
  exec error reported by the wrapper, changes or breaks a start that worked before; (b) ACP `terminal/create`
  commands are host children, not agent descendants, so they escaped the agent's budget; (c) `BindsTo`+`After`
  stops agents before the host can drain, and binding any `*.service` is unsafe. P2s: per-agent percentages are
  not an aggregate budget; probes/sign-in should not be wrapped; report per-launch results apart from the host
  capability; keep the agent's stdout clean. All addressed by the decisions below.

- Code review round 1 (Terra, gpt-6.1-terra xhigh, on `04c49db3b3a`): **FAIL**. P1: placement ran synchronously
  on tokio workers (sometimes under a session gate or the terminals mutex), so a slow user manager would stall
  starts; P1: nothing stopped a session's scope, so detached descendants could keep it alive after the session or
  an abrupt host exit (GOAT 1 stops agent scopes explicitly: `packages/v1/shared/src/AgentScope.ts`). P2: early
  descendants outside the process group, unhandled partial attach failures, and a transient check failure kept
  until restart. All addressed below (decisions 1, 3, 4, 8).
- Code review round 2 (Terra, on `7cf158a15ee`, the last round allowed): **FAIL**, two new P1s, both fixed and
  proven here (decisions 9, 10): a timed-out call replaced the kept answer with one that had no bus details, so
  an owned scope dropped during the backoff was never stopped; and a delayed placement could act on a pid that
  was reaped and reused, adopting and then stopping another process. P2 (fix forward): an ACP terminal created
  in the milliseconds before the agent is placed starts without the agent's scope (see Open Gaps).
- Observed on the Linux lane machine (systemd 255), with a scratch user service (`Restart=always`,
  `KillMode=mixed`) and a scope bound to it (`BindsTo`+`Before`): after `systemctl --user kill -s KILL` of the
  service, the scope went inactive and its process was gone while the service auto-restarted.

## Decisions
1. **Adopt after spawn, in the background (no wrapper).** The child is spawned exactly as before;
   `agent_memory_limit::place` returns at once and a background thread asks the user manager to put that pid into
   a new transient scope (`StartTransientUnit` with `PIDs`, sent with `busctl --user`, env cleared to
   `XDG_RUNTIME_DIR`/`DBUS_SESSION_BUS_ADDRESS`, bounded at 3 s), waits (bounded, 1 s) until
   `/proc/<pid>/cgroup` shows it, then attaches every descendant and process-group member the child started
   meanwhile (all at once, then one by one if that fails; live ones still outside count as `partial`). Nothing on
   the start path waits for systemd, no lock or gate is held across it, and pid, process group, stdio, cwd,
   environment, spawn errors and stop/kill paths are untouched; any failure leaves that agent unlimited, never
   unstarted or delayed. This replaces the `systemd-run --user --scope` wrapper of the first draft (plan audit
   P1 a; code review P1 1); the scope is the same kind of transient user scope systemd-run makes.
2. **Opt-in per launch: `Launch.memory_limit`** (`MemoryLimit::{None, Own, Join(scope)}`, default None). Own:
   Claude session CLI (`engine/inner_process.rs`), Codex app-server (`engine.rs` `start_launched`), ACP session
   agent (`engine/factory_start.rs`, not for probe/text generation/sign-in), SDK engine helper for sessions
   (`helper.rs`; auth/probe/text helpers stay None) and Pi sessions (`pi/session.rs`). Join: ACP client terminals
   join the session agent's scope once it is placed (`client_terminals.rs`), so they share its budget (plan audit
   P1 b). Probes, sign-in PTYs, text generation and other helpers stay None on purpose: short-lived and
   person-driven.
3. **The scope ends with its owner.** `ChildProcess` keeps the owning `Placement`; dropping it (session end, a
   respawn, host shutdown) stops the scope (`StopUnit`; SIGTERM, then SIGKILL after `TimeoutStopUSec=5s`), which
   ends detached descendants too. A join owns nothing; a join whose scope is gone makes (and owns) its own.
   Each successful check also stops `goat2-agent-*.scope` units whose host pid is gone (a crashed host that was
   not a service). Code review P1 2.
4. **Service lifetime.** Only when the host's own cgroup is `/user.slice/user-<uid>.slice/user@<uid>.service/
   <slices>/<unit>.service` for the host's own uid is the scope given `BindsTo=<unit>` and `Before=<unit>`:
   stopping or restarting the service stops the host first (its graceful drain, `KillMode=mixed`), then the
   scopes; a crash with automatic restart stops them too (observed above). Sessions, scopes, the system manager
   and other users' managers are never bound (plan audit P1 c).
5. **Settings: two host environment variables, read at each check.** No HostSettings key, so no settings
   contract change. `GOAT2_AGENT_MEMORY_MAX`: unset = `80%` of physical RAM; `off` disables; else
   `<n>[K|M|G|T]` or `1%`-`100%`; an invalid value disables with the reason. `GOAT2_AGENT_MEMORY_HIGH`: unset =
   `70%` when MAX is the default, none when MAX is set; `off` = none.
6. **Diagnostics.** `HostDiagnosticsSnapshot.agentMemoryLimit` (optional, additive): `state`
   (`available|disabled|unavailable|unsupported`), `memoryMax`, `memoryHigh`, `boundTo`, `reason`, and the
   per-launch counters `confined`, `partial`, `fellBack`, `lastFallback` (capability and per-launch result
   apart). `HostDiagnostics::check_agent_memory_limit` runs the check on the blocking pool at host start and
   logs the answer once (info / warn with reason; nothing off Linux).
7. **Accepted limits (documented in the module).** Limits are per agent, a guard against one runaway, not an
   aggregate budget for all agents; percentages are of physical RAM; swap is not limited; the scope is delegated to
   the user's own manager, so it is a safety net, not a security boundary; what an agent runs in the milliseconds
   before its move counts against the host's cgroup until it is attached; a process that left the agent's tree and
   group before the move (double fork plus setsid within those milliseconds) stays outside and is counted as
   partial.
8. **Checks that may recover are retried.** The check result is kept; one that failed because the manager
   refused or did not answer is checked again after 30 s, doubling to 30 min. A call that times out while placing
   a child suspends placing for that backoff, so later children do not each wait for an unresponsive manager
   (code review P2 4).

9. **Stopping a scope never depends on placing.** A suspended answer keeps the bus details; a stop that fails is
   tried again after 2 s, 10 s, 1 min and 5 min, then waits in a pending list that every later successful
   placement and every check retries.
10. **No pid reuse.** `place› reads the child's start time (`/proc/<pid>/stat› field 22) right after the spawn,
   while the child cannot have been reaped. The placement does nothing once its owner is dropped or the pid no
   longer has that start time, and after the move it checks again: a scope that ended up holding another process
   is neither claimed nor stopped.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_r4_perf_p1_07_linux_cgroup | R4 lane (Linux lane machine) | this change, PR #4423 (open, not merged) | `7d4fd05f519` on base `b919302ea76`, then `f39e69e2878` (non-Linux `dead_code` fix) and this devlog update (2026-12-08) |

## Verification Proofs
On the Linux lane machine (systemd 255, cgroup v2), branch working tree on `806ad517298`:

- `cargo test -p goat2-engine-api --lib agent_memory_limit` -> 9 passed: settings, sizes, call arguments, cgroup
  paths, process tree; fallbacks with reasons; an unresponsive (hanging) busctl leaves four concurrent placements
  unsettled when `place` returns, each ends without a limit and placing is suspended; a scope named for a gone
  host is stopped by the sweep and its process ends.
- `cargo test -p goat2-engine-api --test agent_memory_limit_linux` (state Available) -> adopted with a numeric
  `memory.max`, a second process joined, dropping the join kept the scope, dropping the owner ended the remaining
  process and the scope.
- Red -> green: with `Placement::drop` not stopping the scope, that test failed ("the stopped scope did not end its
  last process"); restored, it passes. With the SDK `ChildProcess` placing `MemoryLimit::None`,
  `cargo test -p goat2-engine-sdk --lib only_an_agent_session` failed ("an available host moves the agent");
  restored, it passes.
- `cargo test -p goat2-engine-acp --lib terminal_commands_join` -> a terminal command runs in the agent's scope.
- Round 2 fixes, red -> green: with the suspended answer dropping the bus details,
  `an_owned_scope_stops_while_placing_is_suspended` failed ("the scope was not stopped while placing was
  suspended"); without the release check, `a_released_or_exited_child_is_never_moved` failed ("systemd was
  called"); restored, `cargo test -p goat2-engine-api --lib agent_memory_limit` -> 11 passed.
- macOS (Mac mini, arm64, review worktree): on `7d4fd05f519` `cargo check`/`clippy -D warnings` found one
  `dead_code` warning (`Shared.pid`/`start_time`, read only on Linux); fixed in `f39e69e2878`. On `f39e69e2878`:
  `cargo check -p goat2-engine-{api,acp,claude,codex,sdk} -p goat2-host-diagnostics -p goat2-host-core --tests`,
  `cargo clippy ... --tests --no-deps -- -D warnings` and `cargo test -p goat2-engine-api --lib agent_memory_limit`
  -> exit 0, 0 warnings, 6 passed.
- Windows 11 (review worktree): on `f39e69e2878` `cargo check` exit 0 and `cargo test -p goat2-engine-api --lib
  agent_memory_limit` exit 0 (6 passed). `cargo clippy --keep-going ... -- -D warnings` exits 101 on both the head
  and its base `b919302ea76` with the same 75 distinct diagnostics (crate, file, message); none only on the head.
  Those Windows clippy failures predate this change (e.g. unused `tokio_output`/`tokio_status` imports in
  `spawn_guard.rs` tests) and stop clippy before `goat2-host-core`.
- Fast CI on PR #4423 head `f39e69e2878`: PR Fast Gate, Fast Rust check, Fast TypeScript checks, Repo Hygiene ->
  success.
- NOT RUN: the `goat2-host-core` test suite (one added call, covered by `cargo check --workspace --tests`, Linux
  and macOS clippy); Windows clippy of `goat2-host-core` (blocked by the pre-existing failures above).

## Open Gaps
- P2 (review round 2, fix forward): an ACP terminal created before the session agent's placement settles (the
  first milliseconds after the spawn, before the ACP handshake normally finishes) starts with
  `MemoryLimit::None›; queue such terminals on the pending placement.
- Faster worktree stat (the second half of PERF-P1-07) is out of this slice.
- An aggregate budget for all agents (a shared parent slice) is not part of this slice.

# Linux agent scopes: explicit OOM policy and tool-versus-agent isolation

## Goal
On a Linux host with per-agent memory scopes, a tool command an ACP agent starts through `terminal/create` that
runs out of memory is killed alone. The agent, its session and its other commands keep running, and ending the
session still ends every command. Host diagnostics say which policy and tool budget apply.

## Baseline & Audit Evidence
Baseline: origin/goat2 `4875288b9f` (2026-12-22). Work class C3 (engine API type, one engine, diagnostics).

- Inferred from code: `crates/goat2-engine-api/src/agent_memory_limit/policy.rs:162-212` starts agent scopes without
  `OOMPolicy`. `crates/goat2-engine-acp/src/client_terminals.rs:459-462` puts every ACP terminal command into the
  agent's own scope (`MemoryLimit::Join`), so agent and tools share one cgroup and one budget, and the kernel may
  pick the agent as the victim of a tool's allocation.
- Observed on systemd 255 with a private user manager: a transient scope with `Delegate=true` and no `OOMPolicy`
  reports `OOMPolicy=continue` and `memory.oom.group` 0. Without `Delegate` it reports `stop`. Agent scopes have
  always set `Delegate=true`, so on this version they did not have the `stop` policy the task brief names. The
  explicit property records the intent and guards against a changed default. The shared cgroup is the
  defect that this change removes.
- Observed on the same manager:
  - An unknown property is refused with `Cannot set property <name>, or unknown property.` and no unit is made.
  - A scope with `BindsTo` on a unit that does not exist is refused with `Unit <name> not found.` and the process
    is not moved.
  - With `BindsTo` and `PartOf` on the agent scope, stopping one tool scope leaves the agent and the other tool
    running, and stopping the agent scope ends the remaining tool.
- Observed on the same manager, the defect: in one 64M scope with an agent holding 30M and five commands taking 10M
  each, the kernel killed the agent and left all five commands running.
- Plan audit (`anthropic/claude-sonnet-5-6` high, on the first plan): **GO-WITH-FIXES**, 2 blockers, both folded
  in. (a) A tool scope without its agent's scope must be bound to the host service (decision 3). (b) The tests
  could pass without making a scope (decision 7).
- Diff review (same reviewer, on `187fdc908d`): **GO-WITH-FIXES**, 1 blocker, in a test. GitHub's runners start jobs
  with `oom_score_adj` 500, so a test that expected to raise a new child to 500 would fail there. The helper now takes
  the target, and the scope tests lower the score first. The P2 findings are under Open Gaps.

## Decisions
1. **Explicit policy on agent scopes.** `OOMPolicy=continue` and `ManagedOOMPreference=avoid`. A manager that calls
   one of them unknown gets the same request without it, and the answer is kept with the check. Any other refusal
   is final, and the memory limits are never left out.
2. **One scope per command.** `MemoryLimit::ToolOf(agent scope)` makes `goat2-tool-<host pid>-<pid>-<n>.scope`
   with its own limits, `OOMPolicy=continue`, and `BindsTo`/`PartOf` on the agent's scope. It has no systemd-oomd
   preference, so systemd-oomd picks commands before agents. ACP client terminals use it. `Join` stays for other
   callers.
3. **Lifetime.** The command's placement owns its scope, so releasing the terminal stops it. Stopping the agent's
   scope stops all of them. If the host is a user service, tool scopes also get `Before=<service>`. Observed:
   without it a command dies while the host still drains, and with it the command stays until the host has
   stopped. A tool scope made after the agent's scope is gone is bound to the host service instead.
4. **Fallback order.** Own scope, else the agent's scope (`last_fallback` says so and the command's OOM score is
   raised), else an own scope without an agent. A command that already ended and left nothing running is not
   counted as a fallback.
5. **Settings.** `GOAT2_TOOL_MEMORY_MAX` (unset: the smaller of the agent maximum and 60% of RAM; `off`: share the
   agent's scope) and `GOAT2_TOOL_MEMORY_HIGH` (unset or `off`: none). As with the agent settings, an invalid value
   makes limits `Unavailable` for agents too, with the variable named. `GOAT2_AGENT_MEMORY_MAX=off` turns off both.
6. **OOM score.** After placing, `oom_score_adj` 500 is written for the command and for what it already started,
   checked by start time and scope membership. A higher score is kept. No `pre_exec`. In the agent's scope (decision
   4) only the command's first process is raised.
7. **Tests that need scopes can insist on them.** `GOAT2_TEST_REQUIRE_MEMORY_SCOPES=1` turns a missing user manager
   from a skip into a failure in the integration test and the terminal test. The unit tests in `imp/tests.rs` still
   skip.
8. **Release ends the command's task.** `supervise` in `client_terminals.rs` lost the release message when it
   interrupted a running command and kept the child until the session ended. It now remembers it.
9. **Diagnostics.** `oomPolicy` (`continue`, or `kill` when the check scope's `memory.oom.group` is 1),
   `toolMemoryMax` and `toolScopesConfined` are optional or defaulted, so older reports still decode.

## Accepted behavior changes
- The agent's budget no longer covers its terminal commands. With the defaults an agent may use 80% of RAM and each
  command 60%, so several large commands together can still exhaust the machine. The kernel then prefers commands.
- A process that a terminal command detached (`setsid`, a build daemon) now ends when the terminal is released.
  Before, it lived until the session ended.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| fix/linux-agent-scope-oom-policy-isolation | Linux OOM isolation lane | this change | base `4875288b9f` (2026-12-22) |

## Verification Proofs
On a Linux machine with systemd 255 and cgroup v2. The machine boots without systemd, so a private `systemd --user`
ran in its own cgroup with a 3G cap, and `GOAT2_TEST_REQUIRE_MEMORY_SCOPES=1` was set. Fix commit `187fdc908d` plus the test
fix after its review:

- `cargo test --locked -p goat2-engine-api --lib agent_memory_limit::` -> 19 passed.
- `cargo test --locked -p goat2-engine-api --test agent_memory_limit_linux -- --nocapture` -> 2 passed. With a 64M
  command limit the kernel reported one OOM kill in the command's scope and none in the agent's or the sibling's.
  The command's own shell went on, and dropping the agent's placement ended the sibling.
- `cargo test --locked -p goat2-engine-acp --lib client_terminals::tests` -> 6 passed.
- `cargo test --locked -p goat2-host-diagnostics --lib host_diagnostics::tests` -> 6 passed. The filter
  `host_diagnostics_tests` is the file name and matches no test.
- Red -> green: without `BindsTo`/`PartOf` the integration test failed ("the command outlived its agent's scope").
  With the old `supervise` loop the terminal test failed ("the released terminal left a process behind").
- 50 runs of the integration, `agent_memory_limit::imp` and terminal tests with `RUST_TEST_THREADS=4` and four busy
  loops -> 0 failures. `an_unresponsive_manager_never_holds_up_a_start` (not changed in what it checks) was left out.
- The unit and integration tests also pass from a shell with `oom_score_adj` 500.
- `cargo clippy -p goat2-engine-api -p goat2-engine-acp -p goat2-host-diagnostics --all-targets --locked -- -D warnings`,
  `cargo fmt --check`, `pnpm check:ratchets` and `scripts/check-layers.py --manifests` -> exit 0. No line changed in
  `crates/goat2-host-core/src` or `crates/goat2-host/src`.
- CI on PR #7031 at `2737f1aa78` (self-hosted Linux runner) failed the runaway test: the command was not killed within
  60 s. Reported by the coordinator: the runner has swap. The test had ignored the result of a direct write to
  `memory.swap.max`, so why it did not hold there is not known. Observed here: the user owns that file and can write
  it, but systemd puts `max` back on `daemon-reload`, while `MemorySwapMax=0` set with `SetUnitProperties` stays.
- The test now sets the swap limit through systemd and checks it. Its allocator stops at 512 MiB, and a failure prints
  the scope's memory and swap state. Red checks: with the memory limit lifted it failed with "ended 3", and with 1 MiB
  of swap allowed it failed on the swap check. 50 runs under the same CPU load -> 0 failures.

NOT RUN: the changed test on a machine with swap (the test machine has none). macOS and Windows builds. A systemd
without `OOMPolicy` on scopes (a fake `busctl` stands in for it).
systemd-oomd choosing a command's scope. A real host as a user service (the stop order was checked with a scratch
service).

## Open Gaps
- P2: when systemd accepts a tool scope but needs more than 1 s to move the command, the command goes to the agent's
  scope and the late scope has no owner. It ends with the agent's scope, later than the terminal's release.
- Scopes limit RAM and not swap (accepted since the first version). On a machine with swap, a runaway command fills the
  swap before it is killed. `MemorySwapMax` on tool scopes would close this and needs an owner decision.
- P2: in the fallback to the agent's scope, processes the command had already started keep their OOM score.
- P2: no test covers raising the score of processes a command had already started.
- An aggregate budget for an agent and all its commands (a shared parent slice) is not part of this change.
- Commands an agent starts itself, without `terminal/create`, are its descendants and stay in the agent's scope.
- P3: `last_fallback` keeps only the latest reason, so a manager that refuses every tool scope shows only as a low
  `toolScopesConfined` count and one reason.

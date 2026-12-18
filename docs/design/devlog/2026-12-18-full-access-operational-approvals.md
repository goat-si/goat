# Full-access operational approvals

## Goal

On a person-owned thread in `RuntimeMode::FullAccess`, operational, fleet, developer and Pen 2
management tools run without a person-approval card. A person is still asked only at a short list
of safety boundaries. `ApprovalRequired`, `Auto`, `AutoAcceptEdits` and `Plan` keep their
existing confirmation behavior.

Owner directive 2026-12-18 (C4 security/permissions, authorized by the owner in the launching
thread).

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `a8a8b7db1a`.

Audit of every `NeedsHuman` and person-approval gate in `crates/goat2-host-mcp-dispatch/`,
`crates/goat2-host-core/` and the control gate they share (`crates/goat2-host-control-runtime`),
read from code at the baseline:

| Gate | Where | Before in FullAccess | After in FullAccess |
|---|---|---|---|
| `bot.create`, `bot.update` (`bot.write` scope) | `goat2-host-control-runtime/src/control/gate.rs` | Card on every call | Runs directly |
| `machine.trust` (Pen 2 peer identity) | same | Card on every call | Runs directly |
| `provider.login` with `handoff: aside` (local and Pen 2 remote) | `goat2-host-ports/src/mcp/provider_lifecycle.rs` `gate_policy_spec` | Card on every call | Runs directly |
| Other provider lifecycle paths (`provider.install`, `add`, `remove`, `logout`, `update`, `set_default`, `check`) | same | Already direct | Unchanged |
| `settings.write` control paths, `machine.forget` | `gate.rs` | Already direct | Unchanged |
| `memory.forget` | `core/mcp_ops.rs` | No approval gate in any mode (isolated threads refused) | Unchanged |
| `terminal.*` (`terminal:read`, `terminal:operate` grants) | `goat2-host-core/src/grants.rs` | Card on every run | Runs directly |
| `ssh.host_add` first-time host key (TOFU) | `goat2-host-mcp-dispatch/src/mcp/ssh_connect.rs` | Sent to the person's Fleet review | Pinned automatically |
| `ssh.host_prepare`, `process.*`, `pull_request.*`, `queue.*`, `goal.*`, `task.cancel` | `extra_dispatch/write_policy.rs` | Already ask only in `ApprovalRequired` | Unchanged |
| `schedule.create/update/delete/run` | `scheduled_tasks/gate.rs` | Already ask only in `ApprovalRequired` | Unchanged |
| `thread_group.spawn` | `mcp/thread_groups.rs` | Passes a child's own `NeedsHuman` through | Unchanged |

## Decisions

Who skips the card: a full-access run the person stands behind. `full_access_person_run` in
`crates/goat2-host-core/src/grants.rs` requires full-access, no Plan mode, and the same
input-provenance rule full-access computer use already uses (`is_full_access_cua_run`). Scheduled
runs, unattended host wakes (PR watch, background wait), untrusted bots and agent-dispatched
inputs with no person's full-access run behind them (a Pen 2 peer launch's first turn included)
keep their card. A child whose whole chain traces back to the person's full-access turn
qualifies, as it does for computer use. The rule applies to the gates this branch lifts
(`bot.create`, `bot.update`, `machine.trust`, `provider.login` with Aside, `terminal.*`,
`ssh.host_add` first-time keys). Gates that already ran directly in full-access keep doing so
for every full-access caller.

Boundary that still needs a person in every runtime mode, FullAccess included:

| Boundary | Where | Why it stays |
|---|---|---|
| Password managers, secret stores, OS lock screens, privacy curtains | Computer Use and Phone Use hard exclusions (`goat2-host-cua`, `goat2-phone/src/guards`), `screen.run` OS permission card | Secret and OS-level surfaces |
| `handoff.create` raw secret or password input | `core/mcp_ops/handoffs.rs` | Secrets never pass through chat |
| `request.ask` | `core/mcp_ops/attachments_requests.rs` | The agent asks the person on purpose |
| Safety classifier `Block` verdicts (for example secret-path exfiltration, blocked writes by untrusted external MCP servers) | `goat2-host-mcp/src/mcp/tool_approval_policy.rs` `SafetyClassifierVerdict` | Hard block, never a card |
| An explicit Decline already recorded in the current run | `gate.rs` `fence_and_authorize_write`, `grants.rs` | A thread raised to FullAccess mid-run keeps the person's answer |
| `project.delete` | `mcp/part5_ops.rs` | Irreversible data deletion (below) |
| `storage.clean`, `machine.decommission` | `gate.rs` | Irreversible data deletion and machine teardown |
| SSH host key that changed since it was pinned | `goat2-host-service/src/ssh/connect.rs` | Fails closed with `HostKeyChanged`; never reaches review |

- `project.delete` soft-deletes the project record. With `force: true` it also deletes the
  project's idle non-bot threads, which may remove thread state and worktrees under the host's
  retention policy. The project workspace folder is never removed. It keeps its single-call card.
- `storage.clean` and `machine.decommission` were not on the owner's allow list and both delete
  data that cannot be restored, so they keep their card alongside `project.delete`. Decided by
  the implementing agent; the owner can move them.
- Decline carry-over (`declined_in_run`): when a thread is raised to full-access in the middle
  of a run, a scope the person declined earlier in that run stays refused (`capability_denied`).
  This covers the scope's retry attempts and any Decline of the same tool inside a code cell
  (cell requests record the tool path, not the exact scope, so the match is by tool). It applies
  to every full-access shortcut, including the existing extra-write (`ssh.host_prepare`, PR
  actions, `process.*`) and schedule gates.
- Mode change during the check: after the log read, each shortcut re-reads the thread's mode and
  refuses with `runtime_mode_changed` if it left full-access or entered Plan mode. A downgrade that
  lands after that point does not stop the call already passing, as before for the existing
  full-access shortcuts. Holding the thread's change fence across the whole operation was
  rejected: a `bot.update` that changes its own session thread's mode would wait on itself.
- `terminal:operate` already required FullAccess, so its approval card no longer appears in any
  mode. `terminal:read` outside FullAccess still asks, with Approve / Always allow / Decline.
- SSH first-time keys: in FullAccess on a top-level owner thread, `ssh.host_add` approves the
  pending key itself with the host-held trust token. The service re-checks that the host still
  shows the same key. The key and token never reach the agent. Plan mode refuses
  `ssh.host_add` and `ssh.host_forget`.
- The external cloud MCP connector scopes (`goat2-host-mcp/src/mcp/remote_mcp_policy.rs`) are an
  OAuth-client boundary, separate from runtime mode, and are unchanged.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/full-access-operational-approvals` | full-access approvals thread | gates, catalog text, tests, this entry | open PR against `goat2`, base `a8a8b7db1a` (2026-12-18) |

## Verification Proofs

On the branch working tree over base `a8a8b7db1a`, Linux:

- `cargo test -p goat2-host-core --lib`: 651 passed, 0 failed.
- `cargo test -p goat2-host-mcp-dispatch --lib`: 624 passed, 4 failed. The same 4 fail on clean
  `a8a8b7db1a` (two settings-schema drift tests on `modelFavorites`, two headless browser tests
  whose tab request is refused on this machine), so they come from the base.

Regression tests added or rewritten:

- `control::tests::machine_trust_runs_directly_in_full_access_and_asks_per_binding_outside_it`
- `control::tests::bot_write_runs_directly_in_full_access_and_asks_per_call_outside_it`
- `control::tests::full_access_runs_operational_gates_directly_and_keeps_irreversible_deletes_gated`
- `core::mcp_terminal_tests::terminal_grant_enforcement_and_full_access_gate` (Decline carry-over)
- `mcp::ssh_connect::tests::ssh_host_add_in_full_access_pins_a_first_time_key_without_a_review`
- `goat2-host` `tests/agent_grants.rs`, `tests/mcp_control_extended.rs`,
  `tests/remote_settings_mcp.rs`, `tests/pending_request_mcp.rs` updated to the new rule.

## Review

- Round 1 (`gpt-6.3-astra`, high, default tier) on `f74acee146`: P1s on caller provenance
  (any full-access caller, a Pen 2 peer launch included, skipped the card), Plan mode on
  `terminal:read`, Declines given inside a code cell, missing Decline checks on the extra-write
  and schedule gates, and mode downgrade races; P2 on the SSH test accepting a failed pin; P3 on
  the `ssh.host_add` catalog text. All fixed as above except the residual downgrade window, which
  is narrowed (mode re-read after the slow checks) and documented.

## Open Gaps

1. Existing boundary tests for `project.delete`, `handoff.create`, Computer Use exclusions and the
   safety classifier are unchanged and still pass in the suites above. No new end-to-end test
   drives them from a FullAccess thread.
2. The Aside handoff in FullAccess is covered at the gate only: passing the gate in a test would
   start the real Aside CLI on the test machine.

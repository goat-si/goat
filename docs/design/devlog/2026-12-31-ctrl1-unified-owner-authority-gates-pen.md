# CTRL-1: one owner authority, direct gates in full access, pen.* by default

## Goal

A top-level conversation of the owner and a top-level conversation of an active bot of the owner can do the same
things. In `full-access` they control GOAT directly. Elsewhere one card in the chat asks. Three actions ask in every
mode: `vaultFenceEnabled`, `machine.decommission` and `identity_set`.

## Baseline & Audit Evidence

Baseline `c848569e7cc` (origin/goat2, 2026-12-31). Read from code at that commit:

- Four sites decided by the kind of thread, two of them in opposite directions. `extra_dispatch/ssh.rs` and
  `control/repl.rs` took User threads only. `mcp_ops/guards.rs` and `part5_ops.rs` (`project.create`,
  `project.update`, `project.clone`, `project.delete`, `thread.delete`) took Bot threads only.
- Six gates asked in full access: `secret.fetch`, `machine.trust`, `machine.forget`, `storage.clean`, turning on
  `shareActiveThreadMcp`, and `workflow.run` with paths outside its workspace.
- The five `pen.*` write tools were off by default. Turning them on would not have helped: the function that enrolls an
  approver key had no production caller, so no signed offer could be approved, and the channel that carried the invite
  had no production subscriber.

## Decisions

- **Owner (2026-12-31):** the policy above. It replaces the 2026-12-29 decision on `machine.trust`, `machine.forget` and
  R4 pairing in [DECISIONS.md](../../DECISIONS.md).
- **One check.** `bot::capabilities::is_local_owner_conversation` and, for MCP callers, `authorize_local_owner`. The
  lineage part moved there from `chrome_authorizer.rs`, which now uses it too. A User thread launched from another machine
  keeps its authority only while that machine is trusted and recorded as a personal origin. Before, any User thread passed.
  A side chat, fork or launch keeps the authority of what it was made from, so one made from a child or worker has none.
- **Checks on the kind of thread that stay.** Workspace, repo map, upload and forge folder checks ask whether a thread has
  a folder. `requires_remote_session_capabilities` decides whether this machine vouches to another one that a person's own
  thread started a launch. Neither decides what the owner may do here.
- **Lifted gates need a person behind the run.** Scheduled, unattended and unverified runs still get a card in
  `full-access`, as for the gates lifted on 2026-12-18.
- **Deletions too (owner, 2026-12-31, asked during this work).** `project.delete`, `thread.delete` and
  `thread.delete_finished` have their own approval code and asked in every mode. They now run directly in a person's
  full-access run. `project.delete` was refused outside full access and now opens a card there. A Decline earlier in the
  run still stands after the thread is raised to full access.
- **`secret.fetch` follows the rule the owner set (owner, 2026-12-31).** #8054 landed during this work. It asked for every
  secret without a rule and let "use without asking" count only behind the Vault fence. The owner decided that in a
  person's full-access run a secret with no rule or with "use without asking" is used directly and without the fence, an
  explicit ask rule still opens a card, and "never share" stays refused. The rule comes from the sealed record, so an edited
  list cannot turn an ask rule into no rule. That needed "no rule" as its own answer in `goat2-host-secrets` (four small
  edits, approved for this change).
- **`pen.*` uses the ordinary write gate.** The approver registry, signed offers, lease argument and invite channel of
  `pen_pairing` had no production path and are deleted, with `humanApproval` and `leaseId` in the tool schemas. An
  approval is bound to the call, the resolved identity and the state generation, and the target is resolved again under
  the run fence. `human_approval_lease` stays for `control.run`, with its own tests for signatures, device keys, leases
  and replay.
- **A new invite is in one answer.** The receipt store and the in-memory replay keep the answer without it. The shared
  redaction rules now know Pen invite tokens and pairing links, so a stored tool result does not hold them either. The
  journal of a `goat_run` cell drops the invite before it writes the step, so a resumed cell does not get it again.
- **An approved call runs on its retry.** `machine.decommission` asks inside its handler, after the router reserved the
  `clientRequestId`. The router kept the pending answer as the result, so a retry after Approve returned it forever. A
  pending grant now releases the key. The card names the machine and says the plan in words.
- **First-time SSH host key.** Outside a person's full-access run the card shows the key's fingerprint. The approval is
  bound to that key. The agent never receives the key or its token.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `feat/ctrl1-unified-owner-authority-gates-pen` | this entry | see the pull request |

## Verification Proofs

Run on 2026-12-31 on the lane Mac with `RUST_TEST_THREADS=4` and the host runtime variables removed.

- PASS cargo fmt --all -- --check
- PASS cargo clippy --locked --all-targets -- -D warnings on the ten touched crates
- PASS cargo test -p goat2-host-mcp-dispatch --lib: 958 passed, 1 failed on incomplete data in its own new test. After
  that was fixed, mcp::ssh_connect: 8 passed
- PASS cargo test -p goat2-host: mcp_part5_ops 11, storage_mcp 6, projects_lifecycle 9, mcp_project_write 2,
  mcp_control_extended, vault_fence_files, mcp_aside_thread_bridge
- PASS cargo test -p goat2-host-control-runtime: 18; goat2-host-core bot and grants: 135; goat2-host-screen journal:
  26
- PASS cargo test -p goat2-host-ports -p goat2-host-api -p goat2-host-mcp-catalog -p goat2-secret-redaction
- PASS packages/secret-redaction tests: 659
- PASS pnpm check:ratchets, check-layers.py --manifests, check-discipline.ts (0 findings), 0 .dSYM,
  scripts/disk-preflight.sh
- PASS after the merge with goat2 (31e4a6814f2): clippy again with goat2-host-secrets added, cargo test -p
  goat2-host-secrets, goat2-host storage_mcp, mcp_part5_ops, mcp_control_extended and vault_fence_files, and
  goat2-host-mcp-dispatch control, pairing, SSH and deletion tests: 186 passed, 1 failed on a wrong step in its own
  new test, which passes after the fix
- FAIL on the lane Mac: goat2-host-mcp --lib, 615 passed and 10 stdio_pool teardown tests failed. This branch does not
  touch that code. The tests wait for end-of-file on a named pipe, and a short script without GOAT code shows that
  this Mac (macOS 26.6.2) never signals it.
- FAIL on the lane Mac: h28_dynamic_workflow_real_os_sandbox_toctou_and_1mib_cap. Its last step runs /usr/bin/python3,
  whose Xcode shim cannot load inside the sandbox there. This branch does not touch the sandbox.
- NOT RUN: both failing groups on the base commit, cargo test --workspace, a live app or a real SSH host, Pen node or
  phone.

## Independent Review

| Round | Commit | Verdict | Findings |
|---|---|---|---|
| 1 (antigravity, gemini-4-hydrogen high) | `f2174f24f8c` | FAIL | P1: invites kept in the `goat_run` journal. P1: a side chat passes the owner check. Four P2. |
| 2 (same model) | `d293c7a084e` | no P0 or P1 in the report received, which was cut off before its verdict line | Both round 1 fixes hold. Three P2, three P3. |
| 3 (same model) | `dc0f7ed3e71` | PASS | No open P0 or P1. Three P3, in the open gaps below. |
| 4 (same model) | `bd2bf720d00`, the merge with goat2 and the `secret.fetch` rule | PASS | No open P0 or P1. One P2, fixed. |
| 5 (same model) | `9aa2a66fc2a`, the fix from round 4 and its new secret reader | PASS | The new row is approved. No findings. |

Round 1 answers. Both P1 are fixed with tests. The SSH review token is now withdrawn on cancellation too. Pairing tests
cover a declined phone, an unknown pairing, a settled alert and a repeated invite. `bot.update` cannot show a made-up bot
id, because an id outside the roster is refused before the card. Channel conversations are refused by their thread id, and
archived bots by the lineage check, so the capability walk is unchanged. `ssh.host_add` still holds the run fence during
the first connection, as before this change: that connection may install and join the machine.

Round 2 answers. A deletion now runs under the same run fence that checked its approval, the owner check is repeated
after the approval, and the checks also read the ceiling of the running turn and refuse an archived thread.
`thread.delete_finished` releases the fence before it deletes, so that a person can stop it midway, and it checks before each
thread that the run is live. A Decline of it holds for another choice of threads in the same run. An approval of
`project.delete` with force holds for the number of threads the card showed. The catalog text of `ssh.host_forget` names owner
bots.

Round 4 answer. The check right before a value leaves the Vault took any record that did not look like an item as one
without a rule. It now opens the record, so an item damaged or changed during the request is refused.
That is a new reader in `scripts/secret-access.tsv`, which asks for a security review of each new row. Round 5 covers it.

## Open Gaps

1. The settings and UCP part of the policy (CTRL-3) and the Vault part (CTRL-2, #8053) land separately.
2. The catalog text of `secret.fetch` and `workflow.run` in `control_extended.json` still says that a person approves in every
   mode. CTRL-2 owns that file.
3. The full-access shortcut of the shared write gate checks the thread's mode again before it passes, without the ceiling
   of the running turn, which it read once before.
4. A `thread.delete_finished` that started in full access goes on when the thread leaves full access midway. Stopping the
   run stops it.

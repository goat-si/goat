# Worktree setup script and hook approval, default ON (R1-L1b)

## Goal
When a `goat.json` setup script or the repository's `post-checkout` hook is new or changed (for
example after a `git pull`), a new worktree thread stops before running it and shows a card with
the script or hook, its full SHA-256, and Approve & Run / Skip (setup only) / Delete thread. Only
the person's approval of exactly the digest shown records it. With that path in place, digest
enforcement for new worktree threads is on by default; `GOAT2_ENFORCE_*=0` opts out.

Add-on (owner, same lane): a git command whose working folder does not exist now says
`Project folder "<path>" does not exist on this machine.` instead of
`Failed to spawn Git process: No such file or directory (os error 2)`.

## Baseline & Audit Evidence
- Baseline `be78dec9ff` (goat2, 2026-12-07).
- Inferred from code: enforcement was opt-in (`setup_script.rs` env readers), the refusal card only
  had Skip/Cancel, and `crates/goat2-contracts/tests/setup_script_approval.rs` asserted that no
  approval frame existed.
- Terra (gpt-6.1-terra, xhigh) plan audit: REQUEST_CHANGES with four P1s and two P2s:
  1. A WS frame alone is not a person principal.
  2. Verification is not bound to the bytes executed.
  3. Default ON would block restore, PR checkout and handoff, which have no card.
  4. The hook key must be `hook:post-checkout`.
  5. (P2) The preview is redacted.
  6. (P2) Digest scope is heuristic.

## Decisions
- One frame, `approve_worktree_script {threadId, expectedRunId, expectedDigest}`. It has no
  `machine` and is closed to extra fields; the digest must be 64 lowercase hex. The host
  approves only when the latest `workspace_preparation` refusal is that run, it showed that
  digest, the workspace has not moved on, and the script or hook still hashes to it (re-hashed
  under the policy and approval-store locks). It then retries the preparation.
- Person boundary (Terra P1-1): the frame is reachable only over the UI WebSocket.
  - Agents do not get the UI token (`GOAT2_HOST_TOKEN` is in `HOST_RUNTIME_ENV_KEYS`, scrubbed
    from every spawned agent).
  - No MCP op builds the frame, the peer RPC allowlist omits it, a paired phone's policy is
    `LocalUiOnly`, and remote threads list it as unsupported in `remoteThreadOps.ts`.
  - This is the same boundary that Project Settings approvals already use.
  - Out of scope: a same-user process that reads the data dir or edits
    `approved-setup-scripts.json` directly. No in-app gate can stop that.
- Execution binding (Terra P1-2), scoped explicitly in code docs: the gate guarantees that content
  differing from the approved digest at check time does not run (a pull, a branch switch, an
  agent's edit before the check). It does not pin the bytes against a concurrent local writer, and
  it does not hash scripts a hook or wrapper calls beyond setup's referenced-file heuristic.
- Default ON only where the card exists (Terra P1-3): new worktree thread preparation, which
  includes forks that prepare through it.
  - Restore (setup and hook), PR checkout and the agent's deferred-setup handoff keep opt-in
    (`*_opted_in`, only `=1`) because they have no approval UI.
  - An approved hook that has changed is refused everywhere, as before.
- Hook approval uses `hook_approval_key` under `repo.worktree_root`, the identity that
  verification reads (Terra P1-4); the e2e test approves and then retries through it.
- Preview (Terra P2-1): hook content is not copied into the thread log, following the same rule
  that hides setup commands as `***`. The card shows the hook's path, the full digest and a note
  that the preview is hidden or shortened and that the approval covers the complete content.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_r1_l1b_worktree_approve | R1-L1b | contract + host + web + defaults + missing-folder error | see PR (2026-12-07) |

## Verification Proofs
Filled in at the end of the loop.

## Open Gaps
- Restore, PR checkout and handoff have no approval card; they stay opt-in. Next step: route their
  refusals to a project-level approval surface, then flip them too.
- Hook and wrapper digests do not cover scripts they invoke (Terra P2-2).

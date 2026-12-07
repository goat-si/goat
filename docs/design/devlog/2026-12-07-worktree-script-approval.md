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
Observed on this branch (tip after Terra round 2), 2026-12-07:
- `cargo test -p goat2-host-worktree --lib`: 172 passed. This includes
  `preflight_names_a_missing_project_folder`,
  `gated_worktree_add_runs_the_verified_hook_for_a_relative_hooks_path` and
  `a_changed_approved_hook_is_refused_only_where_the_hook_gate_is_on`.
- `cargo test -p goat2-host --test worktree_threads`: 34 passed. This includes
  `approve_and_run_runs_only_the_setup_script_the_refusal_showed` (unapproved refused,
  stale/forged/self-computed digests refused, script changed after display refused, person
  approval runs it, upstream change refused again) and
  `approve_and_run_approves_only_the_shown_post_checkout_hook`.
- `cargo test -p goat2-host --test mcp_part5_ops --test worktree_restore --test restore_setup_race`:
  all passed (9 / 13 / 1).
- `cargo test -p goat2-host-core --lib worktree::`: 71 passed, 1 ignored.
- `cargo test -p goat2-host-ws --lib approve`: 1 passed (phone policy is `LocalUiOnly`).
- `cargo test -p goat2-contracts`: every binary passed except `roundtrip`:
  - `approve_worktree_script` fixture added.
  - `setup_script_approval` tests: closed frame, digest shape, `worktree_hook` round trip.
  - `roundtrip::canonical_and_derived_round_trip_and_validate` fails on the root count
    (256 vs 258). This is pre-existing on base: `021cb60d70` (#4253) added the
    `PullRequestClosingIssue[s]` codegen roots without fixtures.
- Red then green for the missing-folder add-on: with both checks disabled the new test failed with
  the owner's exact message (`Failed to spawn Git process: No such file or directory (os error 2)`);
  with them enabled it passes.
- `pnpm -r typecheck`: 0. `pnpm check:ratchets`: 0. `node scripts/check-discipline.ts be78dec9ff HEAD`:
  0 findings after the type-alias fix.
- vitest (`apps/web`): `worktree/*`, `setupRetry`, `turnFork` and `catalogs` pass (48 tests in
  the last run).
- `cargo clippy --no-deps --tests` on the changed crates: no warnings.
- Terra (gpt-6.1-terra, xhigh) passes:
  - Plan audit: REQUEST_CHANGES (addressed as described in Decisions).
  - Round 1 on `af498d3304`: REQUEST_CHANGES. The relative `core.hooksPath` mismatch was fixed by
    pinning the verified directory; the approved-then-changed hook dead end on no-card surfaces
    was fixed by turning the gate fully off there unless opted in.
  - Round 2 on `c1d72b4f52`: APPROVE. Its P3 stale comments are fixed; its P2 note on pinned
    relative hooks is documented below and in the PR.

NOT RUN: the full `cargo test --workspace`, the full `goat2-host` integration suite (only the
worktree/restore/part5 binaries ran), Playwright/browser e2e, packaged app, macOS/Windows.

## Open Gaps
- Restore, PR checkout and agent handoff have no approval card, so their hook and setup gates
  stay opt-in (`=1`). Next step: route their refusals to a project-level approval surface, then
  flip them.
- Behavior change (Terra R2 P2): with a relative `core.hooksPath` and the gate on, GOAT runs the
  source checkout's approved hook. A different hook on the new branch is not run, and neither is a
  hook that only the new branch has.
- Hook and wrapper digests do not cover scripts they invoke (Terra P2-2).
- Pre-existing: contracts `roundtrip` fixture gap from #4253.

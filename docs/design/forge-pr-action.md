# Forge L1: `pull_request.action` (agents change pull request state)

## GitHub stack actions added 2026-12-14

Use `pull_request.read` for both PRs. Call `pull_request.action` with a new
`clientRequestId`, the GitHub `repository` in `owner/name` form, child `number`,
`headRefName` and full `headSha`, the child's current `expectedBaseRefName`, and
`parentNumber`, `parentRefName` and full `parentHeadSha`. Derive branch names
from the read's `headBranch` and `baseBranch` and SHAs from `detail.headSha`.
These fields are required together for the three actions below. Other actions
reject the new fields. Stack actions refuse URLs, inferred links, forks, drafts,
closed PRs, duplicate open PRs sharing a head, default branch heads, auto-merge
and merge queues. Branch names use up to 255 ASCII letters, digits, dots,
hyphens, underscores and slashes, subject to Git ref restrictions.

| Action | Required relationship | Single write |
|---|---|---|
| `restack` | Child targets the named parent and has diverged from it. GitHub's test merge has those exact two parents. | `updateRefs` fast-forwards the child ref from its approved OID to the verified merge commit with force disabled. |
| `fold` | Child is a leaf targeting the parent, includes its tip, has clean merge status, and both layers are free of merge holds. | `createCommitOnBranch` appends one squash commit to the parent ref ID with `expectedHeadOid`. The child stays open. |
| `retarget` | Child is a leaf. The new parent is a different open PR whose head is an eligible base. | PATCH only the named child's base to the approved parent branch. Verify the returned number, branches and SHAs. |

The host checks fresh capabilities and details on both layers under one
credential, applies the panel's update-branch, squash or base-change permission
rules, then delegates to GitHub's internal `pr.stack_action`. In approval-required
mode the grant covers every argument, including the key, and cannot be reused for
another operation. Plan mode refuses writes. Full-access mode keeps its ordinary
policy. No action merges a stack, rewrites history, deletes a branch or automatically
closes another PR.

The GitHub schema at `origin/dev` commit `bd37d35b333b` in
`packages/source-control-github/schema/github.graphql` shows that ordinary
`MergePullRequestInput` (26068) and `UpdatePullRequestBranchInput` (71403)
pin only the child head. A concurrent PR base change could redirect the merge.
The native implementation uses `RefUpdate` (49443) and
`CreateCommitOnBranchInput` (8263) to pin the destination and content directly.
Fold compares complete recursive trees, verifies blob IDs, rechecks both PRs,
and verifies the returned tree and single parent. It refuses truncated trees,
changes to executable files, symlinks or submodules, more than 32 changed paths,
and over 512 KiB of added or replacement content. GitHub metadata such as open
state and the default branch can only be checked before dispatch. Retarget has
no atomic condition on the old base or heads. A concurrent edit can be overwritten.
A missing or inconsistent receipt after any mutation is an unknown outcome.
Read both PRs before deciding what to do and never retry an uncertain write with
a new key. Undo a branch change with a reviewed revert commit. To reverse a
retarget, re-read both PRs and request a separately approved base change.

Focused tests use the fake host and local HTTP replay in
`extra_dispatch_pr_action_tests.rs` and `actions_layers_tests.rs`.
Run `cargo test --locked --lib -p goat2-host-ports -p goat2-host-mcp-dispatch -p goat2-host-forge stack_actions`.

## Original L1 design

> Historical context. Since Forge Track B Step 6B (2026-12-11) the Node forge helper (`apps/forge-helper`) and the `packages/v1/source-control-*` packages this page refers to are gone; every forge provider runs natively in `crates/goat2-host-forge/src/forge/native/`. Their paths below resolve at `82fda87602`.

Status: shipped 2026-12-07 (#4218), lane `goat2_forge_pr_action_mcp`. Owner brief: forge large item L1
(`docs/design/forge-benchmark.md` "Also open: agents cannot change PR state through GOAT 2's MCP").

## Problem

Agents can link, list, watch and read pull requests through GOAT 2's MCP surface, but they cannot
change one. To merge, approve, re-run CI or add a label they shell out to `gh`, which bypasses the
project's forge credential, the panel's write-permission check, the head guard and the approval
policy. GOAT 1 had a family of write tools (`packages/v1/contracts/src/agentSurface/entries/pull_request_writes.ts`
@ `916b5ccc1b2`: `pull_request.action`, `.merge`, `.close`, `.review_submit`, `.labels`,
`.reviewers`, ...). T3 Code and Orca have no agent-facing PR write tool: Orca's bot guide sends agents
to `gh pr merge` (orca `skill-guides/orca-cli/references/bots.md`), T3 Code only has the PR view.
So "T3 / Orca level or better" here means: everything their PR views can do, reachable by an agent
through GOAT's own checked write path.

## What already exists (reused, not rebuilt)

| Piece | Where | Role here |
|---|---|---|
| PR write admission | `crates/goat2-host-forge/src/forge/pr_writes.rs` (`ForgeHost::pull_request_run_action`, `_submit_review`, `_set_labels`, `_request_reviewers`) | Credential pinning, provider capabilities + viewer permissions (`authorize`), merge hold, head guard against a fresh detail read, write-outcome-unknown mapping, cache invalidation. The panel's WS frames go through exactly these methods (`crates/goat2-host-ports/src/forge/ws/pr_writes.rs`). |
| Helper writes | `apps/forge-helper/src/pr-writes.ts`, `drivers/github.ts`, `drivers/github-rerun.ts` (#4156 `68f5a78de63`) | Merge with `expectedHeadOid` (GitHub's match-head-commit), rerun of failed Actions jobs bound to the head, labels, reviewers, reviews. |
| Keyed MCP calls | `crates/goat2-host-mcp/src/mcp/mod.rs` (reservation, `settlement`) | `clientRequestId` replay, `idempotency_mismatch`, `unknown_outcome` keeps the key taken. |
| Approval gate | `crates/goat2-host-core/src/mcp/extra_dispatch.rs` (`ExtraWritePolicy`, `enforce_extra_write_approval`) | Needs-you approval card in `approval-required` (and unknown) runtime mode; plan mode refuses writes. |
| PR target resolution | `handle_pr_detail` in the same file | `url`, `repository` + `number`, or the thread's linked PR; cwd from the link or the thread's worktree. |

## Contract

One additive path, `pull_request.action` (tool `goat_pull_request_action`), `effect: write`,
capability `pr.merge` (its strongest action), `idempotency: key`, `keyRequired: true`,
`reconcile: pull_request.read`. Input and result types live in `goat2-contracts`
(`PullRequestActionMcpInput`, `PullRequestActionMcpResult`, codegen roots), and the catalog's
`inputSchema` is generated from the input type, as `screen.run` does.

Input (`deny_unknown_fields`):

| Field | Type | Notes |
|---|---|---|
| `threadId`, `url`, `repository`, `number` | as `pull_request.read` | Same target rules. |
| `action` | `merge` \| `approve` \| `request_changes` \| `comment` \| `rerun_failed_checks` \| `ready` \| `draft` \| `close` \| `reopen` \| `add_labels` \| `remove_labels` \| `request_reviewers` \| `remove_reviewers` | required |
| `headSha` | full 40/64 hex | **Required** for `merge`, `approve`, `request_changes`, `rerun_failed_checks`; optional for `comment`; refused elsewhere. Must be the head from `pull_request.read`. |
| `mergeMethod` | `merge` \| `squash` \| `rebase` | `merge` only; omitted = first method the PR allows with a head pin. |
| `body` | 1..65536 UTF-16 | Required for `request_changes` and `comment`; optional for `approve`; refused elsewhere. |
| `labels` | 1..25 names | `add_labels` / `remove_labels` only. |
| `reviewers` | 1..25 `{id, kind?: user\|team}` | `request_reviewers` / `remove_reviewers` only; on GitHub `id` is a login or team slug. |
| `clientRequestId` | 1..256 | required |

`merge` and `close` must name their target in the call (`url`, or `repository` and `number`);
the thread's linked PR is never used for them (review R2 P1). Their approval card is bound to that
target, and the handler resolves it again from the same arguments with the same pure parser, so
relinking the thread between approval and dispatch cannot move the write to another PR.

Mapping to the existing host methods (pure function `plan_pull_request_action` in
`goat2-host-ports`, unit-tested):

| action | host method | forge input |
|---|---|---|
| merge | `pull_request_run_action` | `{action:"merge", headSha, mergeMethod?}` |
| rerun_failed_checks | `pull_request_run_action` | `{action:"rerun-failed-checks", headSha}` |
| ready / draft / close / reopen | `pull_request_run_action` | `{action}` |
| approve / request_changes / comment | `pull_request_submit_review` | `{verdict, body, comments:[], expectedHeadSha?}` |
| add_labels / remove_labels | `pull_request_set_labels` | `{labels, applied}` |
| request_reviewers / remove_reviewers | `pull_request_request_reviewers` | `{reviewers, requested}` |

Result: `{threadId, pullRequest:{host, repository, number}, action, status:"accepted", headSha?, summary?}`.
`accepted` means the forge took the request; it does not prove the PR merged (merge queues, auto
checks). Reconciliation is per action (review R1 P2, GOAT 1 `pull_request_writes.ts:79-93`):
state, labels, reviewers, merge and re-run with `pull_request.read` / `pull_request.checks`;
approve, request changes and comment with `pull_request.activity`, whose truncation flags mean
absence is no proof. On `unknown_outcome` the guide tells agents to read first, never resend under
a new key, and tell the user when the outcome cannot be confirmed (GitLab can post part of a review
and its approve-only verdict is not visible in activity).

## Rules

1. **Same permission check as the panel.** Every action runs through `ForgeHost::pr_write`:
   provider capabilities and viewer permissions must both allow it, else
   `permission_denied / not_permitted` before any write.
2. **Exact head.** `merge` requires the full head SHA; the host compares it against a fresh detail
   read and the helper passes it as `expectedHeadOid`, so a push between read and merge refuses
   (`failed_precondition / head_changed`). Approve, request changes and re-run carry the head too.
3. **Honest outcomes.** A transport failure after dispatch, a partial re-run, or an unparsable reply
   is `unknown_outcome` (non-retryable); the router keeps the key taken, so a retry with the same
   `clientRequestId` replays `unknown_outcome` and never writes twice. Nothing is retried.
4. **Approval policy.** In `approval-required` (or unknown) runtime mode the router calls the gate
   before it reserves the key (`crates/goat2-host-mcp/src/mcp/mod.rs`: `authorize_extra_write` at
   the approval-gated check, the keyed reservation after it), so a `needs_human` answer takes no key
   and the same keyed call runs once approved, as `pull_request.link` does today.
   - `merge` and `close`: scope `pr.merge:<stable id of host, repository, number, action, headSha,
     mergeMethod, clientRequestId>` (host and repository lowercased), `allow_session: false`. The
     card names the PR, the action, the method and the short head. An accepted card authorizes only
     a call with that exact target, action, head, method and key; changing any of them asks again.
     The router's key reservation then runs that key at most once (later calls replay or report
     `unknown_outcome`), so one approval is one write. Close carries no head (the forge refuses a
     head guard on close); its card is bound to target, action and key.
   - Every other action: its own scope `pr.write` (never `pr.open`, which `pull_request.link` uses,
     review R1 P1), card wording "change pull requests on their forge (reviews, labels, reviewers,
     ready/draft, re-run checks)", "always allow" offered as for other grants.
   - `full-access` (the default, `docs/DECISIONS.md`) does not ask, as for every other write.
   - Plan mode refuses (router and gate).
5. **Thread only.** Outside MCP clients get `thread_credential_required`; the result is untrusted
   output (contributor-supplied title).
6. **Validation before key or card.** Shape, per-action field rules, target and thread ownership
   are checked before the key is reserved or an approval card opens.

## Fix carried with this slice

`authorize` in `pr_writes.rs` refuses a `headSha` on any action other than merge/auto-merge, but
#4156's panel button and the helper require `headSha` for `rerun-failed-checks`. The host therefore
refuses every re-run before dispatch. Allow the head guard on `rerun-failed-checks` and require it
there (failing-first test).

## Tests (fake forge transport only; never a real repository)

- host-forge: rerun with head authorizes; rerun without head refuses without dispatch.
- host-ports: `plan_pull_request_action` table (each action's required/refused fields, SHA shape).
- host-core host-handler tests with a fake `ScopedForgeBackend` + fixture credential, one per action:
  dispatched method and input; denied permission makes no write; moved head makes no write;
  merge without `headSha` refuses before dispatch; unknown outcome maps to `unknown_outcome`;
  approval-required merge opens a card and does not dispatch.
- host-mcp: catalog entry is listed, keyed, thread-only, untrusted output; registry contract passes.
- contracts: generated schema/TS blessed.

## Not in this slice

Auto-merge enable/disable, update-branch, delete-branch, revert, approve-workflows, comment edits,
review-thread replies/resolution, inline review comments and stacks: the host supports them, but
they are left out to keep the agent surface small; each is one enum row later.


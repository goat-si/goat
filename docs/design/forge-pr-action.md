# Forge L1: `pull_request.action` (agents change pull request state)

Status: design, 2026-12-07, lane `goat2_forge_pr_action_mcp`. Owner brief: forge large item L1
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
checks). The guide tells agents to reconcile with `pull_request.read`.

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
4. **Approval policy.** In `approval-required` (or unknown) runtime mode: `merge` and `close` open
   a per-call needs-you card bound to the PR, action and head (no "always allow"); the other
   actions share the `pr.open` grant with "always allow". `full-access` (the default,
   `docs/DECISIONS.md`) does not ask, as for every other write. Plan mode refuses (router).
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


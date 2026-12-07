# 2026-12-07 forge L1: `pull_request.action` (agents change pull request state)

Branch goat2_forge_pr_action_mcp, on origin/goat2 766c8ed7d4 (the re-run fix landed first as #4206, 51c3b6e107).
Design: [forge-pr-action.md](../forge-pr-action.md). Benchmark: [forge-benchmark.md](../forge-benchmark.md).

## Conclusion

Agents can now merge (exact head), approve, request changes, comment, re-run failed checks, mark ready or draft,
close, reopen, and add or remove labels and reviewers through one keyed MCP path, `pull_request.action`. It
calls the same host write methods as the PR panel (`ForgeHost::pull_request_run_action`, `_submit_review`,
`_set_labels`, `_request_reviewers`), so the provider-capability and viewer-permission check, merge hold, fresh
head comparison and unknown-outcome mapping are shared, never re-derived. Merge and close name their target in
the call and, in approval-required mode, are approved per call (bound to target, action, head, method and key);
other actions share a new `pr.write` grant distinct from `pull_request.link`'s `pr.open`.

T3 Code and Orca have no agent-facing PR write tool (Orca's bot guide sends agents to `gh pr merge`), so nothing
was copied from them; the contract adapts GOAT 1's write tools (`packages/v1/contracts/src/agentSurface/entries/pull_request_writes.ts`
@ 916b5ccc1b2) into one path.

A live bug from #4156 was found on the way: host `authorize()` refused `headSha` on `rerun-failed-checks`, which
the panel and the helper require, so every panel re-run was refused before dispatch. Shipped alone as
goat2_forge_rerun_headsha_fix through lane F, landed as #4206 (51c3b6e107).

## Plan review (terra xhigh, two rounds)

- R1 FAIL: P1 pr.open shared with link (fixed: pr.write); P1 per-call approval not bound (fixed: scope fingerprint
  of target, action, head, method, key); P1 keyed call cannot resume after needs_human (rebutted: the router gates
  before reserving the key, mod.rs approval check precedes the keyed block; withdrawn in R2); P2 reconcile per
  action (fixed in guide).
- R2 FAIL: P1 the gate and handler could resolve different PRs through a relinked thread (fixed: merge and close
  must name url or repository+number; the handler re-parses the same arguments and refuses a mismatch).

## Code review (terra xhigh, round 1: PASS, no P0/P1)

Fix forward (P2):

- A re-run whose head moves between the host's fresh read and the helper's own read is refused correctly but
  reported as "item does not belong to this request" (helper `WritePreconditionError`,
  `apps/forge-helper/src/drivers/github.ts` rerun path, mapped in `pr_writes.rs`), not `head_changed`. Needs a
  distinct helper precondition for a moved head (lane F's helper).
- The handler tests call the gate and handler directly; a router-level test (key store + fake forge) should prove
  that retrying an `unknown_outcome` key dispatches nothing more and that approval happens before reservation.

## Evidence

- goat2-host-forge: `rerun_failed_checks_carries_the_shown_head` red without the authorize change, green with it;
  crate lib suite 306 passed.
- goat2-host-ports `pr_action`: 3 tests (mapping of all 13 actions; field rules; contract refuses unknown fields).
- goat2-host-core `pr_action_tests` (fake scoped backend + fixture credential): each action reaches the right host
  write with the right input; a viewer without permission is refused per action with no write; a moved head is
  refused for merge, approve and re-run; merge without full head or named target is invalid; a timed-out write is
  `unknown_outcome`, non-retryable, sent once; approval-required merge asks per call and an approval does not
  stretch to another head, method, key, PR or close; a declined merge writes nothing; an accepted pr.open grant
  does not authorize an action.
- goat2-contracts: generated schema and TS blessed; roundtrip 43 passed.

## Did not improve / open

- Pre-existing failures on origin/goat2 (reproduced with this branch's `instructions.rs` reverted):
  `core::instructions::tests::every_section_fits_one_codex_instruction_entry` (Inline Live Visuals section is
  4049 bytes) and `mcp::control_extended::tests::settings_schema_matches_host_settings_and_control_allowlist`
  (`lanConnections` missing from SETTINGS_SCHEMA). Not caused or fixed here.
- No UI change: the web tool presentation already names `goat_pull_request_action`.
- Auto-merge, update-branch, delete-branch, revert, approve-workflows, inline review comments and stacks stay
  panel-only; each is one enum row when wanted.
- `full-access` (the default) does not ask before a merge, as for every other write; an owner decision would be
  needed to make merges always ask.


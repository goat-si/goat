## Summary

Agents can now change a pull request's state through GOAT's MCP surface instead of shelling out to `gh`. The new keyed path `pull_request.action` merges at an exact head SHA, approves, requests changes, comments, re-runs failed checks, marks ready or draft, closes or reopens, and adds or removes labels and reviewers.

Every action goes through the same host write path as the PR panel (`ForgeHost::pull_request_run_action`, `_submit_review`, `_set_labels`, `_request_reviewers` in `crates/goat2-host-forge/src/forge/pr_writes.rs`). The panel's checks therefore apply unchanged: provider capabilities plus viewer permissions, merge hold, a fresh comparison against the current head, and unknown-outcome mapping.

- **Exact head:** `merge`, `approve`, `request_changes` and `rerun_failed_checks` require the full head SHA. A moved head is refused with `head_changed`, and GitHub merges carry it as `expectedHeadOid`.
- **Honest outcomes:** an ambiguous write is reported as `unknown_outcome` and is not retryable. The router keeps the `clientRequestId` taken, so nothing is sent twice. `accepted` never claims "merged".
- **Approval:** this applies in approval-required mode. `merge` and `close` must name their PR (`url`, or `repository` + `number`) and are approved per call, bound to target, action, head, method and key. Other actions share a new `pr.write` grant that is separate from `pull_request.link`'s `pr.open`. Full-access mode, the default, does not ask, as for every other write. Plan mode refuses.
- **Scope:** the path is thread-only, and its result is marked as untrusted output.
- **Contract:** `PullRequestActionMcpInput` / `PullRequestActionMcpResult` in goat2-contracts (codegen blessed). The catalog's `inputSchema` is generated from it, and the agent instructions list the path.
- **Docs:** design `docs/design/forge-pr-action.md`, plan-reviewed by terra xhigh over two rounds, every P1 fixed or rebutted. Devlog `docs/design/devlog/2026-12-07-forge-pr-action.md`, plus PROVENANCE rows.

The #4156 panel re-run fix this relies on landed separately as #4206. The contract adapts GOAT 1 `packages/contracts/src/agentSurface/entries/pull_request_writes.ts` @ 916b5ccc1b2. T3 Code and Orca have no agent-facing PR write tool, so no code is copied from them; no T3 or Orca source SHA is pinned.

Review: terra xhigh plan review over two rounds, with all P1s fixed or rebutted. The code review passed in round 1 with no P0 or P1. Its two P2s go to fix-forward (devlog): a re-run head moved between the two reads is reported as the wrong precondition, and no router-level keyed-replay test exists yet.

## Verification

- `cargo test -p goat2-host-core --lib pr_action_tests`: 5 passed. The tests use a fake scoped forge backend and a fixture credential, and cover:
  - each of the 13 actions reaching the right host write;
  - a viewer without permission refused per action with no write;
  - a moved head refused;
  - a merge without a full head or a named target refused as invalid;
  - a timed-out write reported as `unknown_outcome` and sent once;
  - approval-required merge asking per call, with approval not stretching to another head, method, key, PR or close;
  - a declined merge writing nothing;
  - a `pr.open` grant not authorizing an action.

  These tests fail with the handler unwired.
- `cargo test -p goat2-host-ports --lib pr_action`: 3 passed.
- `cargo test -p goat2-host-mcp`: 178 passed.
- `cargo test -p goat2-host-mcp-catalog`: 6 passed.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` then `--test roundtrip`: 43 passed.
- `cargo test -p goat2-host-forge --lib pr_writes`: 22 passed on this tip. The full crate (306 passed, with the re-run fix test red without the fix) was run on the #4206 tree.
- `cargo fmt --all --check`: clean. All results above are on the pushed head, origin/goat2 766c8ed7d4 + this branch.
- No test writes to a real GitHub, GitLab, Azure or Gitea repository.
- Pre-existing on origin/goat2, not touched here: `core::instructions::tests::every_section_fits_one_codex_instruction_entry` (Inline Live Visuals 4049 bytes) and `mcp::control_extended::tests::settings_schema_matches_host_settings_and_control_allowlist` (`lanConnections`).
- NOT RUN: `pnpm -r typecheck` / `pnpm check:ratchets` (no node_modules on this VM; generated TS is codegen output, checked by `goat2-contracts --test generated`), `cargo clippy`, `cargo test --workspace`.

## Checklist

- [x] Scope stays focused and avoids unrelated cleanup.
- [x] Focused regression tests were added or updated for behavior changes.
- [x] Docs or provenance notes were updated when needed.
- [x] Security-sensitive changes (permissions, forge writes) were explicitly reviewed and preserve GOAT 2's `full-access` default.
- [x] No carried contributor work.


# Forge L6: remote PR worktrees

## Goal
Check out a pull request into a GOAT-managed worktree on the machine that owns a remote thread, and start the
thread there, only when that machine advertises the capability. Design: [forge-remote-pr-worktree.md](../forge-remote-pr-worktree.md).

## Baseline & Audit Evidence
- Baseline `origin/goat2` `ddb7dce38` (observed: `git log -1 origin/goat2`).
- Hidden on purpose as a recorded gap in train 31b `9d37699aa` (observed: docs/lanes/right_panel_git_pr.md row 23; owner
  refusal in crates/goat2-host-core/src/ws/remote_panel/mod.rs:65-77; UI `!machine` at V1PullRequestDetailSurface.tsx:396).
- Orca pinned at `38a769c1fc4` (observed: shallow clone in scratch); WSL gate refuses background touches only (read).
- Owner's PR checkout keyed its durable receipt by the raw peer `clientRequestId` (terra round 1 P1; observed red: B's own
  request with A's id answered `idempotency_conflict` before the fix).

## Decisions
- Owner capability `ui_remote_panels.pr_worktree/1`; origin refuses older owners with `remote_outdated` (lane).
- UI capability through `MachineNewThreadOptions.prWorktreeCheckout`, set by the origin from the owner's hello (lane).
- Peer PR checkout keys scoped to the sending machine (terra P1, lane fix).
- Critical disk refused before the PR fetch (terra P2, lane fix).
- WSL gate not applicable (user act); Orca's stale-head fallback not adopted (lane).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_forge_remote_pr_worktree` | L6 | host + web | see READY report (2026-12-07) |

## Verification Proofs
Observed on this branch (Linux lane VM):
- `cargo test -p goat2-host --test remote_panels -- remote_pr_worktree_checkout_runs_on_owner older_owner_never_receives remote_git_status_actions_branches_refs_diff_and_role_authorization` -> 3 passed.
- Peer-scoped key red-first: same test with the scoping line disabled -> `idempotency_conflict` (failed); restored -> passed.
- `pnpm exec vitest run --project browser src/v1/seam/goat2/forge/PrCheckout.browser.test.tsx` -> 20 passed.
- `pnpm typecheck` (apps/web) -> ok; `pnpm check:ratchets` -> ok; `cargo clippy -p goat2-host-peer -p goat2-host-forge -p goat2-host-core -p goat2-contracts --all-targets -D warnings` -> clean.
- Suite results for peer, contracts, forge, host-core, host-ws and the full two-host files: see the READY report.
NOT RUN: macOS and Windows runs (Linux VM only); a forced critical-disk case inside `checkout_worktree`; a real forge (never in tests).

## Open Gaps
- Setup script for PR worktrees (local and remote).
- Orca-style start on an older head after a transient fetch failure (would report `isOnPullRequestHead: false`).

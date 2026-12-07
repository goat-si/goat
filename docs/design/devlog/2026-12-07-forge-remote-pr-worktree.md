# Forge L6: remote PR worktrees

## Goal
Check out a pull request into a GOAT-managed worktree on the machine that owns a remote thread, and start the
thread there, only when that machine advertises the capability. Design: [forge-remote-pr-worktree.md](../forge-remote-pr-worktree.md).

## Baseline & Audit Evidence
- Baseline `origin/goat2` `ddb7dce38` (observed: `git log -1 origin/goat2`).
- Hidden on purpose as a recorded gap in train 31b `9d37699aa` (observed: docs/lanes/right_panel_git_pr.md row 23; owner
  refusal in crates/goat2-host-core/src/ws/remote_panel/mod.rs:65-77; UI `!machine` at V1PullRequestDetailSurface.tsx:396).
- Orca pinned at `38a769c1fc4` (observed: shallow clone in scratch); WSL gate refuses background touches only (read).

## Decisions
- Owner capability `ui_remote_panels.pr_worktree/1`; origin refuses older owners with `remote_outdated` (lane, plan).
- UI capability through `MachineNewThreadOptions.prWorktreeCheckout`, set by the origin from the owner's hello (lane, plan).
- WSL gate not applicable (user act); Orca's stale-head fallback not adopted (lane, plan).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_forge_remote_pr_worktree` | L6 | host + web | plan (2026-12-07) |

## Verification Proofs
NOT RUN: all (plan stage).

## Open Gaps
- Setup script for PR worktrees (local and remote).

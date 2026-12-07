# Forge: GitHub parity with T3 Code, Orca and GOAT 1 (lane GH)

## Goal
GOAT 2's GitHub forge matches or beats T3 Code and Orca, feature by feature, through the live host and the
packaged app. Cycle 1 writes the parity table and an ordered slice list in
[forge-github-parity.md](../forge-github-parity.md); later cycles land one slice per PR.

## Baseline & Audit Evidence
- Baseline: origin/goat2 `961aeda384` (2026-12-07; research started at `102a48ff14`, only forge host.rs and cli_credentials.rs differ). Sources: T3 Code `1516df5c74da` (MIT, T3 Tools Inc.),
  Orca `1ff2ea4ccf43` (MIT, Lovecast Inc.), GOAT 1 origin/dev `98ff572b9c`.
- Starting table: [forge-benchmark.md](../forge-benchmark.md) (lane F). Since that table, lane F landed
  rerun failed checks (#4156, `68f5a78de6`) and failed job log excerpts (#4188, `2a3a51bf2d`).
- Research: seven read-only gpt-6.1-terra xhigh tasks, one per area (auth, list, detail, CI, write,
  notify, links), reading source at the pins (inferred from code, not run).

## Decisions
- Out of scope (owned by other lanes): gh account choice per host, Settings token, GitLab login, merge-queue
  wake, credential lookup order (lane F); pull_request.action MCP (L1); GitHub App sign-in (L2); cross-repo
  search (L5); remote PR worktrees (L6); Azure DevOps (L3); Gitea (L4).

- Slice order (lane GH, 2026-12-07): the 37 slices in forge-github-parity.md "Ordered slice list", smallest and
  most valuable first; first three are GH-01 required-check labels, GH-02 rebase wake, GH-03 terminal-pass
  activity in the PR watch. GH-02/GH-03 touch the PR watch, which lane F's merge-queue wake also touches: agree
  order with lane F before building.
- Spot checks (OBSERVED by reading code at `961aeda384`): `required` per check reaches the web model and is never
  rendered; pr_watch.rs never evaluates `rebaseRequired`; viewed-file fold helpers have no viewed-state source.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_forge_github_parity | lane GH | cycle 1 parity doc | in progress (2026-12-07) |

## Verification Proofs
Cycle 1 is docs only: no builds or tests apply.
NOT RUN: runtime verification of any table row (every row is a source read unless marked RUN).

## Open Gaps
See the ordered slice list in [forge-github-parity.md](../forge-github-parity.md); items needing a design are listed under it.

# Maintainers

This document defines GOAT 2's repository maintenance, review, contributor-attribution, batched-CI, and merge policies. It is authoritative for governance and integration; [`AGENTS.md`](./AGENTS.md) summarizes these rules for agents.

## Maintainer responsibilities

- **Project owner & maintainers** (managed via `goat-si/goat` GitHub repository settings): project direction, `goat2` integration and batch landing, security-boundary review, contributor carry/attribution verification, and Nightly/Stable release authority.
- **Immutable authorship:** authorship credit in git history, release tags, release notes, and code comments is never rewritten or stripped, including if a maintainer steps down.

## Branch & integration model

- **`goat2`** is the default branch and single active development and integration line for GOAT 2 (`dev` is retained for GOAT 1 maintenance releases only).
- **Serial / batched local landing:** ready lane branches land via `scripts/lane-merge.sh` (or `scripts/lane-merge.sh --batch` for up to 6 branches per train), gating the combined tip locally before pushing to `goat2` (`docs/operations/landing-speed.md`). CI workflows, `scripts/lane-merge.sh`, `rust-toolchain.toml`, and workspace-wide `Cargo.lock` changes land alone (`rollup=never`).
- **One branch, ordered commits, one PR:** for new batch/carry lanes, prefer one branch with ordered commits and one PR to `goat2` rather than multi-PR stacks unless review clarity explicitly calls for stacked PRs.
- **No force-pushes to `goat2`:** fix forward or revert cleanly (`git revert --no-edit <sha>`).

## Compressed / batched CI policy (maintainer decision)

- **Fast PR & push checks:** `.github/workflows/ci.yml` runs only the fast Linux subset on `push` and `pull_request` (`Repo Hygiene`, plus path-filtered `Fast TypeScript checks` and `Fast Rust check`). `.github/workflows/v1-packages.yml` runs only on `packages/v1/**`, `@goat2/contracts-rs`, `@goat2/usage-model`, and root pnpm/TS manifests.
- **Manual full-suite dispatch (`lane=full`):** the full suite (`Rust` lint + 6 test shards, `Pen (Go)`, `Web & Desktop`, `Web browser`, `Mobile`) runs **only** via manual `workflow_dispatch` on an exact `goat2` commit using `scripts/ci-full.sh <sha> [--lane full|rust|web|mobile|pen]`.
- **Batch discipline:** never dispatch `lane=full` per PR. Merge green PRs serially or in a batch train, then run one `scripts/ci-full.sh <tip-sha>` check for the batch (and always before cutting a release). If the batch run is red, pause new merges on the broken surface, bisect by squash locally, fix `goat2`, and resume once green.
- **Concurrency asymmetry:**
  - `pull_request`: `cancel-in-progress: true` keyed on event + ref so superseded PR pushes stop immediately.
  - `goat2` branch pushes: `cancel-in-progress: false` so an in-flight push check finishes while newer pushes coalesce behind it.
  - `workflow_dispatch`: keyed on `github.run_id` with `cancel-in-progress: false` so later pushes never cancel requested batch or release evidence. Cancel superseded manual runs explicitly with `gh run cancel`.
- **Exact-head proof:** missing, skipped, cancelled, timed-out, or older-head runs never count as passing evidence. Never rerun passing checks on unchanged code. Never allow `[skip ci]` in a squash commit subject.
- **Policy lock:** never add macOS/Windows `pull_request` jobs or full-suite `push` triggers to CI workflows.

## Review policy

- **Risk-tiered review (`AGENTS.md` "Review rules"):**
  - Full independent review is required for risky and security-boundary surfaces: store/log/fold, secrets/redaction, auth/credentials, Pen 2 mesh/control, Computer Use/`screen_run`, keyed MCP, process/sandbox/permissions, contracts, GitHub Actions workflows, and release automation.
  - UI-only, test-only, docs-only, and trivial fix-forward slices get a light check or none.
  - At most two review rounds; only P0/P1 findings block, while P2/P3 fix forward.
- **Review feedback style:** review in English with exact `file:line`, concrete failure mode, and a suggested fix. Prefer direct fix-forward or carrying a contributor PR with full attribution over stalling contributors behind repeated blocking `REQUEST_CHANGES` rounds when only small fixes or rebases remain.
- **Merge-union vigilance:** two independently green branches can breach a downward-only ratchet (`pnpm check:ratchets`, `scripts/ratchets.json`) or an exhaustive union when combined. Verify the merged tree (`git merge-tree --write-tree` or batch tip gate) before landing.

## Contributor commit recognition, carry & fork-push policy

Every external contribution that lands — whether merged directly, rebased, carried, superseded, or partially reimplemented — **must** retain verifiable GitHub contributor attribution.

### 1. Fork push-permission (`maintainerCanModify`) decision tree

Before modifying or carrying a contributor pull request `#<n>`:

1. **Inspect fork permissions:**
   ```bash
   gh pr view <n> --json maintainerCanModify,isCrossRepository,headRefName,headRepositoryOwner,headRefOid,author
   ```
2. **Case A — `maintainerCanModify == true` (contributor allowed maintainer edits):**
   - When a small follow-up fix or rebase is needed and editing the contributor's PR branch is appropriate/authorized, push directly onto their fork branch while preserving their commits and git authorship (avoiding unnecessary `REQUEST_CHANGES` friction), or squash-merge their PR directly with `--match-head-commit <headRefOid>` keeping contributor attribution intact.
   - Note: writing to someone else's fork is an external side effect. If pushing risks clobbering active work on their branch or is not authorized for the lane, treat it as Case B and leave their fork untouched.
3. **Case B — `maintainerCanModify == false` (org fork, "Allow edits by maintainers" unchecked, read-only/deleted fork) or direct fork push is unauthorized/risky:**
   - Create a clean carry branch/PR from current `origin/goat2`.
   - Reference the original PR explicitly in the PR body (`Supersedes #<n>` or `Carries #<n>`, plus `Closes #<issue>` if applicable).
   - Preserve the contributor's original commits (cherry-pick/replay) **and** include their verified `Co-authored-by:` trailer in the branch commit, PR description, and final squash message.
   - Close the superseded PR only **after** the carry lands on `goat2`, linking the exact landed commit SHA.

### 2. Mandatory `Co-authored-by:` trailer & account-linked email

- Prose credit (`"Reimplements #N by @user"`) is **not** read by GitHub's contributor graph. A literal trailer is required:
  ```text
  Co-authored-by: <Name> <<id>+<login>@users.noreply.github.com>
  ```
- **Use a GitHub-linked email:** contributors frequently commit with unlinked work or local machine emails. Look up the contributor's GitHub user ID (`gh api users/<login> --jq '.id'`) and prefer `<id>+<login>@users.noreply.github.com` (or a confirmed account-linked email) so GitHub resolves the trailer to their account.
- **Distinguish authors from reporters:** add `Co-authored-by:` for people who authored code, tests, or concrete carried design patches; credit issue reporters in prose unless they authored code.

### 3. Squash-merge credit preservation & post-landing verification

- **Beware custom squash bodies:** passing `--body` to `gh pr merge --squash` or writing a manual squash message replaces the PR description and branch commit trailers. Always embed every `Co-authored-by:` trailer explicitly in the final squash commit message, and always pass `--match-head-commit <headRefOid>` when merging a contributor PR.
- **Verify the actual landed commit, not the proposal:** after merging or landing a carry, inspect the exact landed commit object (`MERGE_OID`):
  ```bash
  git fetch origin goat2
  git log -1 --format=%B "$MERGE_OID"
  ```
  Confirm the literal `Co-authored-by:` trailer survived and resolves to the contributor's GitHub login (e.g. via GitHub GraphQL `Commit.authors { nodes { name email user { login } } }`).
- **Forward repair if credit was ever dropped:** never force-push or rewrite published/protected history. Record the missed attribution in `CREDITS.md` (citing the source PR, author, and landed SHA) and land that forward repair commit with the author's verified account-linked `Co-authored-by:` trailer.

## Release authority & branch cleanup

- **Releases:** GOAT 2 Nightly and Stable releases are maintainer-controlled via `scripts/goat2-release.ts` and `.github/workflows/goat2-release.yml` (details in [`docs/RELEASE.md`](./docs/RELEASE.md)). Every production release requires exact-commit green `ci.yml` `lane=full` evidence (all 6 `REQUIRED_CI_JOBS`), local release gates, Ed25519 feed/`SHA256SUMS.sig` signing, and Developer ID macOS signing/notarization on `mac-studio`.
- **Branch & worktree cleanup:** sweep finished local lane worktrees with `scripts/sweep-lane.sh`. Before deleting any remote branch manually, verify it is not protected, not an open PR head/base, and not holding unique unlanded product code (squash merges rewrite ancestry, so verify content equivalence rather than ancestry alone; keep a tip manifest/bundle backup when bulk-cleaning).

## Security reports

- **Pre-disclosure confidentiality:** do not post undisclosed vulnerabilities, reproduction steps, exploit reasoning, or draft advisories in public issues, PRs, or tracked files (`docs/`, `AGENTS.md`, etc.). Keep pre-disclosure security working notes strictly in local scratch space (`~/.cache/goat2/scratch/` or `mktemp -d`) and delete them once fixed and disclosed.
- **Private reporting:** report undisclosed security vulnerabilities privately via GitHub private vulnerability reporting on `goat-si/goat` (**Security** tab -> **Report a vulnerability**). If unavailable, open a minimal public coordination-only issue with zero vulnerability details.
- **Public boundary:** only the shipped fix, its regression test, release notes, and post-disclosure security notes (`docs/security-notes.md`) belong in tracked history.

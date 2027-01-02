# Maintainers

This document defines GOAT 2's repository maintenance, review, contributor-attribution, batched-CI, and merge policies. It is authoritative for governance; [`docs/operations/landing-speed.md`](./docs/operations/landing-speed.md) is authoritative for how changes land, and [`AGENTS.md`](./AGENTS.md) summarizes these rules for agents.

## Maintainer responsibilities

- **Project owner & maintainers** (managed via `goat-si/goat` GitHub repository settings): project direction, `goat2` integration and batch landing, security-boundary review, contributor carry/attribution verification, and Nightly/Stable release authority.
- **Immutable authorship:** authorship credit in git history, release tags, release notes, and code comments is never rewritten or stripped, including if a maintainer steps down.

## Branch & integration model

- **`goat2`** is the default branch and single active development and integration line for GOAT 2 (`dev` is retained for GOAT 1 maintenance releases only).
- **Three-stage landing:** each PR passes fast CI on its exact head, a coordinator batches 5–10 ready PRs into one `ci:train` PR and squash-merges it, and the full suite runs before a release or to recover a red base (`docs/operations/landing-speed.md`). Only docs-only changes, urgent hotfixes and CI repairs squash-merge directly. CI workflows, `scripts/lane-merge.sh`, `rust-toolchain.toml`, and workspace-wide `Cargo.lock` changes land alone (`rollup=never`).
- **One branch, ordered commits, one PR:** for new batch/carry lanes, prefer one branch with ordered commits and one PR to `goat2` rather than multi-PR stacks unless review clarity explicitly calls for stacked PRs.
- **No force-pushes to `goat2`:** fix forward or revert cleanly (`git revert --no-edit <sha>`).

## Compressed / batched CI policy (maintainer decision)

- **Owner & contributor PR lifecycle (fast-only -> train -> full CI before a release):**
  1. **Draft PRs (owner & contributor):** skip expensive TS/Rust compiles (`Repo Hygiene` + `Detect changed areas` + `PR Fast Gate` only) until marked **Ready for review** (`ready_for_review`) or explicitly opted in via a maintainer `ci:*` label.
  2. **Ready PRs (owner & contributor):** run **fast-only** by default — `Repo Hygiene`, `Repo Ratchets & Bloat Gate`, path-filtered `Fast TypeScript checks`, and changed-crate-scoped `Fast Rust check` (`cargo check --lib --bins`; `scripts/ci-select-rust-crates.py` computes affected crates + workspace reverse dependents from `cargo metadata --no-deps --locked`, falling back fail-open to `--workspace` on root manifest/lockfile/toolchain/CI edits). `Fast Windows Rust check` runs when Windows or platform code or Rust manifests change.
  3. **Fork PR runner & cache isolation:** contributor fork PRs **never** run on self-hosted `lidge` runners (`github.event.pull_request.head.repo.full_name == github.repository` keeps forks strictly on `ubuntu-latest`). `fast-check-cache-refresh.yml` starts `lane=warm-fast-cache` on `goat2` when the hosted `fast-check` or `fast-check-windows` cache is missing or out of date, while hosted PR runs set `save-if: false` so they read the warm cache without evicting the 10 GB repo cache LRU. Rust jobs on lidge keep their target folder on the slot's own disk instead. Dependabot PRs skip the code checks until a maintainer adds `ci:run` or `ci:full` and stay on hosted runners (#5570, `docs/operations/dependabot.md`).
  4. **Train -> manual full verification:** the coordinator batches green owner and contributor PRs into a `ci:train` PR, with the fast CI green on each exact head and the local test results in each PR body, and squash-merges the train (preserving contributor `Co-authored-by:` trailers per the attribution rules below). The full suite (`scripts/ci-full.sh <tip-sha>`, `lane=full`) runs on the `goat2` tip before a release cut and to recover a red base, not continuously between releases. If the full run turns red, pause merges on the broken surface, bisect by squash locally, fix `goat2`, and resume once green.
- **Selective small-slice opt-in on PRs (maintainer-applied labels, standard `pull_request` — never `pull_request_target`):**

  | Label | Effect on Draft PR | Effect on Ready PR |
  |---|---|---|
  | `ci:run` | Run normal scoped `Fast TypeScript checks` + `Fast Rust check` | No-op (already runs) |
  | `ci:rust-test` | Run **only** `PR Rust tests (opt-in)`: one job per `lane=full` Rust test shard that holds a touched crate (`core`, `engines`, `host-crates`, `host-lib` for `goat2-host` sources, `host-it-<i>-of-3` for changed `goat2-host` integration tests; `smoke` for `Cargo.lock`/CI-only changes), each testing only its touched crates | Adds `PR Rust tests (opt-in)` |
  | `ci:rust-full` | Run `--workspace --all-targets` `Fast Rust check` + `PR Rust tests (opt-in)` + `PR Rust clippy (opt-in)` | Widens the Rust checks to `--workspace --all-targets` + adds Rust tests and Clippy |
  | `ci:web` | Run **only** `PR Web & Desktop (opt-in)` (four parallel jobs: `build-desktop`, web unit Vitest shards `unit-1-of-3`..`unit-3-of-3`) | Adds `PR Web & Desktop (opt-in)` |
  | `ci:macos` | Run **only** `PR macOS lint & tests (opt-in)` | Adds `PR macOS lint & tests (opt-in)` |
  | `ci:mobile` | Runs the full `native-ios.yml` and `native-android.yml` jobs (Android on `lidge`, iOS on `mac-studio`; fork and Dependabot PRs on hosted runners) when the PR touches their paths; starts nothing in `ci.yml` | Same |
  | `ci:full` | Run all fast checks (`--workspace`) + all PR opt-in slices | Adds all PR opt-in slices (`rust-full`, `rust-test`, `web`, `macos`, `PR Web browser (opt-in)`) and the full native app jobs |
  | `ci:train` | For a coordinator's train PR only: tests of the changed areas, or the full PR matrix when shared contracts, lockfiles or core CI change | Same |

  All PR opt-in jobs use distinct names (`PR ... (opt-in)`) so they never satisfy release `REQUIRED_CI_JOBS` and are skipped on `lane=full`.

  Except for `ci:train`, these labels are for a merge freeze or an explicit request by the owner or a maintainer, never a routine step of a PR (owner 2026-12-27). Before a squash-merge the maintainer checks that `PR Fast Gate` and `Repo Ratchets & Bloat Gate` are green on the exact 40-character head SHA and that the PR body lists the local results and what was not run, then merges with `--match-head-commit <head>`. Details: `docs/operations/landing-speed.md`.
- **Manual targeted & full-suite dispatches (`workflow_dispatch`):**
  - Full release/batch verification: `scripts/ci-full.sh <sha> [--lane full|rust|windows|macos|web]` (required for releases; ignores `crates`).
  - Tiny targeted Rust crate slice on any branch/PR ref:
    ```bash
    gh workflow run ci.yml -R goat-si/goat --ref <branch> -f lane=rust-crates -f crates=goat2-host-ws,goat2-contracts
    ```
  - Manual fast-only or hosted-cache warm: `-f lane=fast [-f crates=...]`, `-f lane=warm-fast-cache` or `-f lane=warm-hosted-cache`.
- **Concurrency asymmetry:**
  - `pull_request`: `cancel-in-progress: true` keyed on event + ref so superseded PR pushes stop immediately.
  - `goat2` branch pushes: `cancel-in-progress: false` so an in-flight push check finishes while newer pushes coalesce behind it. A push whose head commit is a PR merge (subject has `(#N)` or starts with `Merge pull request #`) skips every job in 0s; force pushes and direct pushes/branch merges run the fast subset (owner 2026-12-08).
  - `workflow_dispatch`: keyed on `github.run_id` with `cancel-in-progress: false` so later pushes never cancel requested batch or release evidence. Cancel superseded manual runs explicitly with `gh run cancel`.
- **Exact-head proof:** missing, skipped, cancelled, timed-out, or older-head runs never count as passing evidence. Never rerun passing checks on unchanged code. Never allow `[skip ci]` in a squash commit subject.
- **Policy lock:** never add macOS/Windows `pull_request` jobs or full-suite `push` triggers to CI workflows.

## Review policy

- **Risk-tiered review (`AGENTS.md` "Review and landing"):**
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
   - When a small follow-up fix or a merge of the current base is needed and editing the contributor's PR branch is appropriate/authorized, push directly onto their fork branch while preserving their commits and git authorship (avoiding unnecessary `REQUEST_CHANGES` friction), then land it like any other PR, keeping contributor attribution intact.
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

- **Releases:** GOAT 2 Nightly and Stable releases are maintainer-controlled via `scripts/goat2-release.ts` and `.github/workflows/goat2-release.yml` (details in [`docs/RELEASE.md`](./docs/RELEASE.md)). Every production release requires exact-commit green `ci.yml` `lane=full` evidence (every job in `REQUIRED_CI_JOBS`), local release gates, Ed25519 feed/`SHA256SUMS.sig` signing, an ML-DSA-65 signature on Stable, and Developer ID macOS signing/notarization on `mac-studio`.
- **Branch & worktree cleanup:** sweep finished local lane worktrees with `scripts/sweep-lane.sh`. Before deleting any remote branch manually, verify it is not protected, not an open PR head/base, and not holding unique unlanded product code (squash merges rewrite ancestry, so verify content equivalence rather than ancestry alone; keep a tip manifest/bundle backup when bulk-cleaning).

## Security reports

- **Pre-disclosure confidentiality:** do not post undisclosed vulnerabilities, reproduction steps, exploit reasoning, or draft advisories in public issues, PRs, or tracked files (`docs/`, `AGENTS.md`, etc.). Keep pre-disclosure security working notes strictly in local scratch space (`~/.cache/goat2/scratch/` or `mktemp -d`) and delete them once fixed and disclosed.
- **Private reporting:** report undisclosed security vulnerabilities privately via GitHub private vulnerability reporting on `goat-si/goat` (**Security** tab -> **Report a vulnerability**). If unavailable, open a minimal public coordination-only issue with zero vulnerability details.
- **Public boundary:** only the shipped fix, its regression test, release notes, and post-disclosure security notes (`docs/security-notes.md`) belong in tracked history.

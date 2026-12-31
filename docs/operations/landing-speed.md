# Landing changes on `goat2`

This is the authoritative three-stage landing policy for owner and contributor PRs. It supersedes older
lane, desk and local push instructions, including the Delivery section in [PART1](../lanes/PART1.md).
**Never rebase or force-push a PR branch**, including a stacked child or a train. Never force-push `goat2`.

## 0. Required evidence

Every ready PR needs a successful `PR Fast Gate` and the dedicated [Repo Ratchets & Bloat Gate](#01-repo-ratchets--bloat-gate).
UI changes also need `UI screenshot` from the current head. Check the exact head SHA and all activated jobs.
A successful push run, a different head or a skipped required job cannot satisfy this requirement.

### 0.1 Repo Ratchets & Bloat Gate

Run this gate on **every ready PR** on any base, including docs-only, fork, Dependabot and train PRs.
Verify that the merge commit has the exact PR base and head as parents. Apply both the trusted base rules
and the candidate head rules to the combined result, independently of TypeScript and Rust path filters.
Both must pass. A PR cannot relax its own checks, remove a ceiling or raise a baseline.
Run `node scripts/check-discipline.ts` and `pnpm check:ratchets` locally.
See [diff discipline](../../scripts/check-discipline.ts), [ratchets](../../scripts/check-ratchets.ts)
and [ceilings](../../scripts/ratchets.json).

| Scope | Rule |
|---|---|
| PR size | No limit. Above 500 net production lines the check prints the number and recommends splitting by responsibility. It never fails for size. |
| Modules | Over-limit files cannot grow. Effective line limits are 500 for TS/JS, 600 for `.mjs`, 800 for non-Rust tests and 1,000 for Rust, including tests. Avoid re-export wrappers and mechanical splits. |
| Functions | Production TS/JS functions have budgets of 200 lines and 40 branches. Neither metric may grow above its own limit or existing larger value. |
| Tests | Across growing test files, at most 100 added lines may come from areas where tests outgrow same-directory, same-stem production additions. Inline Rust tests count as tests. Review what to keep for any new test file, at least 8 net new tests or at least 150 net new test lines. |
| Comments | Explain external constraints, safety invariants or public contracts. Remove history, narration and commented-out code. Limit ordinary blocks to four lines and, above 30 added comment lines, comments to 25% of added source lines. |
| Repository | Total test files, test lines and comment lines are reported for visibility. Test files over 1,000 lines cannot increase against the base. All quality ceilings remain downward-only. Use `node scripts/check-ratchets.ts --lower` to lock in quality improvements. |

Prefer a clear API, then static checks, then executable proof. Default to zero new tests. Extend the owning
suite when existing checks miss a significant regression. A useful test fails when behavior breaks and
survives an internal refactor. Test observable results or accessibility semantics. Avoid duplicate sibling files,
static markup, CSS class checks and self-assertions. Put one-off proof in the PR. Transfer coverage for
auth, data integrity, persistence, concurrency and protocol behavior before removing old tests.
[Independent review](../../AGENTS.md#review-and-landing) is required for mass deletions.

Where a rule permits an exception, put `// discipline-allow: <rule-id> <reason>` on the affected line or
immediately above it. Give a specific reason of **at least 12 characters**. Each exception covers **one rule on one path**.
For a file contribution to `test-bloat-ratio`, add the directive within its first three lines. Explain it in
review. It excludes only that path from that sum in this diff. File and function
caps and repository ceilings have no exemption. Mock calls, source reads and test quality violations
are compared per path and rule against the base. Branch names and commit prefixes have no effect.

## Stage 1. Individual PR

1. Review locally under [AGENTS.md](../../AGENTS.md#review-and-landing). Run affected checks on the final
   head, including those Fast CI omits. Follow disk preflight rules before heavy commands. Record exact commands
   and results in the PR body, with `NOT RUN:` and a reason for anything omitted.
2. Push stable dependencies early. A child can start on its parent's branch. Merge needed parent updates into
   the child. After the parent lands, retarget the child to `goat2`, merge `origin/goat2` into it and verify
   the remaining diff and checks. Resolve conflicts by merging the current base once, then push normally.
3. Mark the PR ready. Use Fast CI without `ci:*` labels. Only an owner or maintainer request or a merge freeze
   warrants extra slices. Reserve `ci:train` for Stage 2. After any push refresh local proof, checks and UI
   evidence for the new head.
4. Send READY to the coordinator with PR number, branch, full SHA, dependencies, review, local results and risk.
   A lane unable to open a PR supplies its pushed branch or verified bundle, title and body so the coordinator
   can open it and check Stage 1. All feature PRs, including TypeScript-only PRs, wait for batching.

Only **docs-only changes, urgent hotfixes and CI repairs** may squash-merge directly after all required checks
pass. Pin the verified head with `gh pr merge <pr> --squash --match-head-commit <sha>` and preserve
[contributor credit](../../AGENTS.md#contributor-commit-attribution--fix-carry-policy).

### CI routing

| Area | Local proof | Default Stage 1 | Stage 2 with `ci:train` |
|---|---|---|---|
| Rust | `cargo test --locked -p <crate>` and affected Clippy checks with `--all-targets` | Linux `cargo check --lib --bins` on affected crates and reverse dependents. Hosted Windows cross-check with the same scope for platform paths, OS API or cfg changes, and Rust manifest or dependency changes | When Rust is selected, Linux and Windows check `--all-targets` and CI runs changed-crate tests |
| Web and desktop | Affected packages' unit and browser suites | Path-scoped lint, types and parity checks | Desktop build, changed web unit and compiled tests, bounded Chromium tests excluding `browser-perf` |
| macOS helpers and install scripts | `scripts/test-computer-use-helper.sh` and affected installer tests | Applicable hygiene checks | `pr-macos` for affected paths |
| Native apps | Changed app build and tests | iOS static checks and Android preview Kotlin compile on matching paths | Same native workflows. Full native builds and tests require `ci:mobile`, `ci:full` or manual dispatch |
| Contracts and core CI | Affected suites and `cargo clippy --workspace --all-targets --locked -- -D warnings` for shared Rust inputs | Scoped fast checks | Shared contracts, root Cargo files, Rust toolchain, pnpm lockfile or core CI routing changes escalate to the full PR matrix |

[CI](../../.github/workflows/ci.yml) uses `ci:run` for draft fast checks, `ci:rust-test` for scoped tests,
`ci:rust-full` for workspace checks, tests and Clippy, `ci:web` for desktop and web unit jobs, `ci:macos` for
the macOS slice and `ci:full` for the full PR matrix. The Rust checks under `ci:rust-full` and `ci:full` use
`--all-targets` on both platforms. Use `lane=windows` for a manual Windows run. Verify login, mesh and Pen
changes with the affected suites locally. There are no dedicated PR labels for those areas or Windows.

## Stage 2. Coordinator train

**Assemble the train.** Batch 5–10 ready PRs or cut a periodic batch. Recheck each head and apply pinned
changes in dependency order to a branch from current `goat2`. Keep one squash per member for diagnosis.
Return conflicting members and their dependents to their lanes.

**Declare the members.** Open a same-repository train PR against `goat2` with the single routing label
`ci:train`. Put exactly one unindented `train-manifest` fence in the PR body. List each member once in
application order, using its numeric PR number and full lowercase 40-character head SHA.

```train-manifest
[{"pr":123,"sha":"0123456789abcdef0123456789abcdef01234567"},{"pr":124,"sha":"89abcdef0123456789abcdef0123456789abcdef"}]
```

Each member must be ready with a successful latest CI run against its own base, `PR Fast Gate` and
`Repo Ratchets & Bloat Gate` on the pinned head. A train cannot be a member of another train. Missing or stale
entries fail verification. The combined tree must equal the tree of the declared members. Once that is proven, the
100-line total for added tests is not applied again to the sum of the members, because each one passed it on its
own. All other discipline checks and repository ratchets still apply to the combined diff.

**Land a stack.** One train can carry a parent and its children. A member may target the branch of an
**earlier** member instead of `goat2`, as long as both branches are in this repository, the child's pinned head
contains the parent's pinned head, and the first member of the chain targets `goat2`. Keep children on their
parent's branch while they wait. Every layer passes its own checks against its own parent. A CI run from before
the last retarget or force push of the base does not count. A missing, later, fork or outdated parent fails
verification. Leave out a parent and you must leave out its children.

A child's gate runs the rules of its parent's branch. If a parent changes the CI workflow or the check scripts, land
it before its children instead of in the same train.

`git merge --squash` conflicts on a child whose parent is already squashed. Apply the child from its parent's
pinned head, then commit it as one member.

```sh
tree=$(git merge-tree --write-tree --merge-base=<parent-sha> HEAD <child-sha>) && git read-tree -u --reset "$tree"
```

After the train lands, close its members, then retarget every remaining open child of a landed parent to
`goat2`, merge `origin/goat2` into it and wait for new checks. Delete a parent's branch only after that. GitHub
moves children by itself only when the parent PR was merged. Train members are closed, so deleting the branch
first closes the open children.

**Recheck and land.** Fix failures on the train PR. If `goat2` moves, merge the new base into the train,
resolve conflicts, push and recheck the resulting head, even for disjoint or docs-only changes. A changed
member must pass Stage 1 again. Update the train and manifest together. Recheck the base, head and manifest
before squash-merging with `--match-head-commit <sha>`. Preserve each contributor's `Co-authored-by:` trailer
in the final message, verify attribution on the landed commit and report its SHA to the lanes.

[Slice reuse](../../scripts/ci-slice-reuse.py) may credit previously successful Fast Rust (Linux and Windows), wire budget and opt-in jobs on the same PR
when [input fingerprints](../../scripts/ci-slice-fingerprint.py) match. `ci:no-reuse` forces a fresh run.
All matrix parts must have successful proofs. Desktop-only edits rerun the desktop build and invalidate
web unit proofs when their selected tests or dependencies change. Forks, Dependabot and Stage 3 never
reuse results. The repository policy job always runs on ready PRs.

### Failed checks

Reproduce the failing command locally and bisect member squashes if needed. Remove the culprit and dependent
changes together or fix forward, then verify the updated train. Investigate flakes in isolation and record
known base failures with an owner. Neither permits skipping required checks or raising ratchets. After
landing, send a repair or dependent reverts through Stage 1, newest dependent first.

## Stage 3. Release or base recovery

Run `scripts/ci-full.sh <sha>` once on the exact `goat2` tip before a Nightly or Stable cut, or to recover
a red base. Reserve `lane=full` for those events. Only a successful full dispatch on the release SHA counts
as [release evidence](../RELEASE.md). The PR matrix cannot substitute for it.

## Historical measurements

The [December 2026 measurements and research](https://github.com/goat-si/goat/blob/51d05d16507594844e6505b38eb311d204bf5b93/docs/operations/landing-speed.md#1-what-slowed-us-down-measured-2026-12-03)
record the original per-push CI bottleneck and local sharding experiments.

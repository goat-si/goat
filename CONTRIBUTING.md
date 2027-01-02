# Contributing to GOAT 2

Thanks for helping build GOAT 2.

- Architecture & structure: [`docs/structure/README.md`](./docs/structure/README.md) and [`docs/DECISIONS.md`](./docs/DECISIONS.md)
- Maintainer roles, review, carry-attribution, and merge policy: [`MAINTAINERS.md`](./MAINTAINERS.md)
- Agent-facing repository, disk, and CI rules: [`AGENTS.md`](./AGENTS.md)
- Release channels and verification gates: [`docs/RELEASE.md`](./docs/RELEASE.md)

You do not need to read or write anything in [`docs/design/devlog/`](./docs/design/devlog/README.md) to
contribute. That folder is engineering memory kept by maintainers and their agents. Follow the principles
in this guide, open a pull request, and we will take it from there.

## Branches

- **`goat2`** — the default branch and single active development and integration target for GOAT 2 pull requests. Nightly and stable GOAT 2 releases are cut from verified commits on `goat2`.
- **`dev`** — GOAT 1 maintenance line only (not a GOAT 2 integration target).
- **Stacked child PRs** targeting another open PR's head branch are welcome for review clarity; retarget them to `goat2` once the parent lands or closes.
- **Rebase pull requests** bringing a stale branch onto current `origin/goat2` are welcome; name the source PR or commits in the description.

## CI policy (compressed / batched — maintainer decision)

- Agents: follow the [pull request guide](.agents/skills/goat2/references/pull-requests.md).
  Upload UI evidence with `scripts/pr-evidence-upload.sh`; never commit PR-only screenshots.
- **Both owner and contributor PRs run fast-only by default** in [`.github/workflows/ci.yml`](./.github/workflows/ci.yml): `Repo Hygiene`, `Detect changed areas`, `Repo Ratchets & Bloat Gate`, `PR Fast Gate`, path-filtered `Fast TypeScript checks` (typecheck, oxlint and parity checks), and changed-crate-scoped `Fast Rust check` (`cargo fmt --check`, `cargo check --lib --bins` on affected crates + workspace reverse dependents via `scripts/ci-select-rust-crates.py`; falls back to `--workspace` when root `Cargo.toml`/`Cargo.lock`/`rust-toolchain.toml`/`.cargo/` changes). Changes to Windows or platform code, or to Rust manifests, also get a Windows cross-check. Most Rust tests do not run on a PR, so run the affected ones locally.
- **Open WIP work as a Draft PR:** Draft PRs skip expensive TS/Rust compiles (running only `Repo Hygiene`, `Detect changed areas`, and `PR Fast Gate`) so iterative pushes stay fast and avoid wasting runner minutes. When you mark the PR **Ready for review**, scoped fast checks start automatically.
- **Fork PR runners & warm cache:** contributor fork PRs run on GitHub-hosted `ubuntu-latest` (never on self-hosted `lidge` runners) and restore the warm `shared-key: fast-check` Rust dependency cache maintained from `goat2`, while scoping `cargo check` to only the affected crates instead of the whole workspace.
- **Docs/Rust-free skipping & v1 packages:** docs/governance-only PRs skip both fast code checks; Rust-free web/mobile/desktop-src PRs skip `Fast Rust check`. [`.github/workflows/client-packages.yml`](./.github/workflows/client-packages.yml) runs on Ready PRs (and pushes) touching `packages/{contracts,shared,pen-protocol}/**`, `@goat2/contracts-rs`, `@goat2/usage-model`, `@goat2/client`, or root pnpm/TS manifests.
- **Selective PR slices & batched squash integration:** maintainers can opt any Draft or Ready PR into a targeted slice via labels (`ci:run`, `ci:rust-test`, `ci:rust-full`, `ci:web`, `ci:macos`, `ci:mobile`, `ci:full`). A maintainer batches approved PRs into one train PR, whose `ci:train` label runs the tests of the changed areas, and squash-merges it into `goat2` (preserving contributor authorship / `Co-authored-by:`). Your own PR is then closed, not merged. The full matrix (`Rust`, `Cross-platform` Windows and macOS, `Web & Desktop`, `Web browser`) runs via manual `workflow_dispatch` on the `goat2` tip before a release (`scripts/ci-full.sh <sha>`). The steps are in [`docs/operations/landing-speed.md`](./docs/operations/landing-speed.md).
- **Never** add macOS/Windows `pull_request` jobs or full-suite `push` triggers to CI workflows. PRs that reverse this policy will be closed.

## Pull request contract

Opening a PR for a bug you hit does not require prior permission. Opening an issue first helps for larger or architecture-shaped changes, where aligning early avoids wasted work.

- Fill every section of [`.github/PULL_REQUEST_TEMPLATE.md`](./.github/PULL_REQUEST_TEMPLATE.md) (`Summary`, `Verification`, `Checklist`).
- **Evidence, not assertions:** list the exact commands you ran and their results. Claims like `"tested"` or `"CI passes"` without commands and outcomes are not evidence. Never report an unrun suite as passing.
- **Focused regression coverage:** behavior changes in `crates/`, `apps/`, `packages/`, or `pen/` should include focused regression tests near the changed subsystem.
- **Screenshots:** if a PR changes UI in `apps/web/` or `apps/desktop/`, drag screenshots into the PR description. Changes to `apps/mobile-ios/` or `apps/mobile-android/` need an upload with `scripts/pr-evidence-upload.sh` ([Local validation](#local-validation)). Never commit screenshot images to the branch.
- **Security-boundary surfaces:** changes touching authentication, credential/secret handling, sandboxing/permissions, Pen 2 crypto/mesh, GitHub Actions workflows, or release automation require explicit maintainer security review before merge.
- **Linked issues:** include `Closes #<number>` when the PR resolves an issue.

## Contributor credit & attribution commitment

GOAT 2 preserves contributor authorship and commit credit:

- Pull requests that merge on their own keep your git authorship. One that lands in a train gets a `Co-authored-by:` trailer for you in the squash commit.
- If a maintainer carries, rebases, supersedes, or fixes forward your pull request (for example when a fork cannot be edited by maintainers or needs rebase/review fixes to land cleanly), the landing commit **must** preserve your commits or carry a literal, GitHub-account-linked `Co-authored-by: <Name> <<id>+<login>@users.noreply.github.com>` trailer in the final commit/squash message so your work appears on GitHub's contributor graph and your profile.
- Prose credit alone is not sufficient, and authorship credit in git history, tags, and release notes is never rewritten or stripped. If a landing ever drops attribution on a published/protected branch, open an issue so maintainers can record forward attribution in `CREDITS.md` and a forward attribution commit.
- Note: GOAT 2's default runtime mode is `full-access` across all engines (`docs/DECISIONS.md`); PRs must not silently change default runtime-mode semantics without an explicit owner decision.

## Local validation

Tooling requirements are pinned in [`package.json`](./package.json) (Node `26.12.1`, pnpm `12.14.0`) and [`rust-toolchain.toml`](./rust-toolchain.toml) (Rust `1.95`).

Run the checks relevant to your change before marking a PR ready for review:

```bash
# Rust workspace checks and focused crate tests
cargo fmt --check
cargo check --workspace --all-targets --locked
cargo test --locked -p <touched-crate>

# Layer boundaries and static quality ratchets (enforce both Rust and TS rules)
python3 scripts/check-layers.py --manifests
pnpm check:ratchets

# TypeScript workspace typecheck and tests
pnpm -r typecheck
pnpm --filter @goat2/web test
```


- **File size guidance:** Do not create new god files (multi-thousand-line monoliths); keep new modules cohesive within `pnpm check:ratchets`. Existing files around ~1,000 lines are readable as-is—avoid mechanical file-splitting churn unless a file is genuinely growing into a monolith.
- **Client parity pairs:** a file that starts with `// Parity-Pair: <path>` has a counterpart in the other client core (TypeScript or Rust). Review and update that counterpart and their shared golden vector in the same PR.
- The pairs are listed in [`scripts/client-parity-pairs.json`](./scripts/client-parity-pairs.json). Run `pnpm check:parity`, `cargo test --locked -p goat2-client-core` and `pnpm --filter @goat2/client test` after a change to either side.

On Linux with glibc older than 2.38 (Ubuntu 22.04, Debian 12), add `--features goat2-host/semantic-onnx-dynamic` to the
cargo commands above that build goat2-host (`cargo check --workspace`, `cargo test -p goat2-host`); the README's
"Development" section explains why and how to run the ONNX inference tests there.

If running the full workspace suite (`cargo test --workspace --locked`) is impractical locally due to resource constraints, run at least the focused regression tests exercising your change plus `cargo check`, `pnpm -r typecheck`, `python3 scripts/check-layers.py --manifests`, and `pnpm check:ratchets`, and record the exact commands, results, and unrun coverage in the PR's `Verification` section.

UI changes under `apps/web/`, `apps/desktop/`, `packages/bot-face/`, `packages/provider-icons/`, or `packages/agent-cursor/` require a screenshot or short video in the PR description. Drag it into the description; never commit screenshots to the branch. Test files (`*.test.ts(x)`), e2e specs and snapshot directories alone are exempt. A maintainer can add `ui-screenshot-waived` or comment “no UI change” (then re-run the check); a PR author cannot waive their own PR by comment. Native app changes (`apps/mobile-ios/`, `apps/mobile-android/`) need Light and Dark captures of the current head uploaded with `scripts/pr-evidence-upload.sh` ([`AGENTS.md`](./AGENTS.md) section 8).


## Security reports

Do not disclose undisclosed vulnerabilities, secrets, or exploit steps in a public issue, PR, or tracked file. Follow [`MAINTAINERS.md#security-reports`](./MAINTAINERS.md#security-reports) for private reporting and pre-disclosure handling.

Workflow changes run actionlint on pull requests and pushes to goat2. CODEOWNERS requests review; approval enforcement is decided through repository rulesets.

### Change discipline

Run `node scripts/check-discipline.ts` to check added lines against `origin/goat2`. For a necessary exception, add a same-line or preceding comment `discipline-allow: <rule-id> <reason>`. CI and lane landing check each change.

Pull requests have no size limit. Above 500 net production lines the check prints a note that recommends splitting by responsibility, and it still passes.

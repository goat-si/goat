# Opt-in Incremental CI Slice Reuse for `ci:train` and Opt-in PR Labels

## Goal
Avoid re-spawning runners for already-passed opt-in PR test slices (`pr-rust-test:*`, `pr-rust-clippy`, `pr-macos`, `pr-web:*`, `pr-web-browser`) when a fix commit, `goat2` merge, or rebase is pushed onto a `ci:train` or opt-in labeled PR (`ci:rust-test`, `ci:rust-full`, `ci:web`, `ci:macos`, `ci:full`), while preserving strict gate soundness, 0 Actions cache eviction, fork/Dependabot isolation, and Stage 3 `lane=full` freshness.

## Baseline & Research / A-Gate Decisions
- Baseline commit: `1ae79a83d9e` (`origin/goat2`, 2026-12-29).
- Proof persistence comparison (`RESEARCH-GATE-01`):
  - **Rejected — Option A (`actions/cache` receipts):** Hard-blocked on self-hosted `lidge` / `mac-studio` jobs by `scripts/check-ci-cache-policy.test.ts`, pressures the 10 GB repo cache budget, and lacks server-verified workflow/job conclusion binding.
  - **Rejected — Option B1 (pure Jobs API without input binding):** Unsound across `synchronize` pushes, `HEAD^1` drift, and dynamic diff-selected shards.
  - **Rejected — Option C (`upload-artifact` JSON receipts):** Extra ~3–5 s/job upload + download/unzip latency, artifact UI clutter, and still requires `runs/{id}/jobs` correlation because artifacts lack `job_id` and span all `run_attempt`s.
  - **Chosen — Option B2 (Forward Proof Step + GitHub Actions Runs/Jobs API) + Retroactive Two-Tree Verification:**
    - Zero Actions cache usage (0 bytes), zero artifact uploads, zero new third-party actions.
    - Scopes `permissions: { contents: read, actions: read }` solely to `changes` (workflow-level stays `contents: read`).
    - Passing opt-in slice jobs emit a `success()`-gated final step `Slice proof [v1 <slice_key> <fp40>]`.
    - Pre-existing runs without proof steps (such as an already-open train PR whose prior run passed unaffected slices before this workflow landed) are recognized retroactively via bounded progressive fetch + `git log --name-only M_prev..HEAD^1` zero-overlap check + per-commit canonical `ci.yml` check + git-object-store two-tree fingerprint equality.
- A-Gate Pre-Build Review (2 rounds, Gemini Neon high):
  - Round 1 (`REVISE`) surfaced 3 P0s and 4 P1s (tamper-then-revert coverage of `changes` + reuse scripts + lagging-base handling via `compare/{base}...{head}`; `git log --name-only` vs `git diff` for base-branch reverts and PR-diff overlap; `(repo, pr_number, base_branch, runner_class)` fingerprint binding; retroactive escalation parity for `pr-web-browser:full` and `host-it-*`; full cross-boundary scanners for Rust/Web/macOS/`check:ratchets` base-ref baselines; multi-commit progressive fetch; `goat2-release.test.ts` hosted-only regex guard on `changes`/`ci-pr-gate`).
  - Round 2 (`APPROVE`) confirmed all fixes plus 3 precision safeguards (truncated `>=300`-file compare directory-listing fallback, `.git/shallow` boundary check, and `forward` vs `retro` canonical hashing).

## Implementation Summary
- `scripts/ci-slice-fingerprint.py`: Pure Python 3 stdlib content-addressed SHA-256 fingerprinter reading directly from git object store (`git ls-tree -r -z` + `git cat-file --batch`). Covers Cargo transitive dependency closures, implicit forward deps (`goat2-pen-testkit` -> `goat2-pen-cli`, `goat2-host` sibling engine bins, `host-*` helper binaries & pnpm workspace), `vendor/cua-driver-contract/`, 8 repo-scanning Rust crates, automatic `include_str!`/`include_bytes!` & `apps/web` relative-escape scanners, `pr-macos` workspace Clippy + installers + `LICENSE`/`NOTICE` + Swift helper, `pr-web:build-desktop` repo-wide `check:ratchets` + `HEAD^1` frozen baseline JSON blobs, bound dynamic commands/files, and canonical per-job `ci.yml` execution hashing.
- `scripts/ci-slice-reuse.py`: Pure Python 3 stdlib PR prior-run resolver executing inside `changes` (`Resolve incremental slice reuse proofs`) BEFORE any opt-in matrix job starts. Enforces fork/Dependabot/`ci:no-reuse` disablement (no token passed, 0 API calls), tamper-then-revert checks, newer-failure blocking, multi-run accumulation, retroactive two-tree verification, fail-open fallback on API/history errors, and clear stdout + `GITHUB_STEP_SUMMARY` tables (`RUN (reason: ...)` vs `REUSE (fingerprint=..., prior_run=...)`).
- `.github/workflows/ci.yml` (`+92/-9` lines, zero edits to `steps.detect`/`pr_rust`/`pr_web` to minimize merge surface): Job-level `actions: read` on `changes`, `id: reuse` step, output wiring with `||` fallbacks, `Slice proof` steps on the 5 opt-in jobs, `reused=` logging in `ci-pr-gate`, and registration of the new Python test suites in `hygiene`.
- Tests & Docs: `scripts/ci-slice-fingerprint.test.py`, `scripts/ci-slice-reuse.test.py`, extended `scripts/ci-train-routing.test.ts`, updated `AGENTS.md` and `docs/operations/landing-speed.md`.

## Active Branches / SHAs
| Branch | Scope | Base SHA (`origin/goat2`) | Tip SHA |
| --- | --- | --- | --- |
| `feat/ci-train-incremental-reuse` | `.github/workflows/ci.yml`, `scripts/ci-slice-{fingerprint,reuse}.{py,test.py}`, `scripts/ci-train-routing.test.ts`, `AGENTS.md`, `docs/operations/landing-speed.md`, this devlog | `fe74019ce3b` (merged PR #7776) | `4f50bf4b048` + devlog finalization commit |

## Verification Proofs
- Independent C-Gate Final Diff & Security Review (Gemini Neon high):
  - Round 1 (`REVISE`): caught 2 P0 tamper-then-revert bypasses (`scripts/ci-select-{rust-crates,web-tests}.py` missing from `GUARDED_TRUST_PREFIXES`; `python3` without `-I` allowing `scripts/*.py` stdlib shadowing) and 1 P1 false-green prefix bug (`CRATE_TEST_SCAN_PREFIXES["goat2-host-ws"]` missing trailing `/`), plus 4 P2 hardening items (`pen/` in `BUILD_DESKTOP_RATCHET_PREFIXES`, 3 web cross-boundary files, `break` on truncated job pagination, segment-exact Cargo workspace glob).
  - Round 2 (`APPROVE` on `4f50bf4b048`): 0 remaining P0/P1 findings; verified clean merge with `origin/goat2` (`fe74019ce3b`, PR #7776) and retroactive compatibility across PR #7776's Stage 1 edits.
- `python3 -I scripts/ci-slice-fingerprint.test.py -v` -> PASS (9/9).
- `python3 -I scripts/ci-slice-reuse.test.py -v` -> PASS (8/8).
- `python3 -I scripts/ci-select-web-tests.test.py` -> PASS (12/12).
- `python3 -I scripts/ci-rust-tests.test.py` -> PASS (9/9).
- `python3 -I scripts/ci-select-rust-crates.test.py` -> PASS (40/40).
- `python3 -I scripts/ci-fast-check.test.py` -> PASS (20/20).
- `actionlint -shellcheck="$(which shellcheck)" .github/workflows/ci.yml` -> PASS (0 errors).
- `ruby -ryaml -e 'YAML.safe_load_file(".github/workflows/ci.yml"); puts "YAML valid"'` -> PASS.
- `python3 -I scripts/check-workflow-pins.py` -> PASS (27 files, every `uses:` ref pinned).
- `node --test scripts/ci-train-routing.test.ts scripts/ci-wire-budget-gate.test.ts scripts/goat2-release.test.ts scripts/ci-windows-tests.test.ts scripts/check-discipline.test.ts scripts/release/signpath-workflows.test.ts scripts/check-workflow-pins.test.mjs .github/scripts/windows-release-cache.test.cjs .github/scripts/fast-check-cache.test.cjs` -> PASS (103/103).
- `node --test --test-name-pattern='all workflows|ci\.yml|setup-cargo-xwin|windows-sdk-cache|wire-budget|native|jobs that can run|pr-cache-cleanup|hardcodes|lidge slot' scripts/check-ci-cache-policy.test.ts` -> PASS (14/14).
- `node scripts/check-surface-parity.ts --no-diff` -> PASS (`0 finding(s)`).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (`0 finding(s)`).
- `git diff --stat origin/goat2 -- crates/goat2-host-core/src` -> empty (`+0L`).
- `NOT RUN:` Live GitHub Actions `ci:train` PR run and live retroactive lookup against GitHub API (branch is not pushed to `origin` per coordinator delivery contract; verified locally via synthetic git merge repos + fake GitHub API harnesses, live workspace fingerprint tests, `actionlint`, YAML parse, pin checks, and workflow contract tests); `pnpm check:ratchets` (worktree has no `node_modules` installed; no JS/TS production code or Rust code was modified).

## Open Gaps
- None. Verified git bundle, `pr-body.md`, and `SHA256SUMS` delivered to coordinator via `origin.report`.

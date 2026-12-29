# Stage 2 `ci:train` Batch/Train Merge Flow

## Goal
Implement the JUN-approved 3-stage Batch/Train merge policy for `goat2` so individual PRs stop regressing `lane=full` before releases while keeping Stage 1 individual PRs fast and Stage 2 train PRs focused on changed areas.

## Baseline & Audit Evidence
- Baseline commit: `1162b557bc84df387e70fed961f71b63985519f7` (`origin/goat2`, 2026-12-29).
- Observed in `.github/workflows/ci.yml`:
  - Stage 1 fast checks run on hosted `ubuntu-latest` (`hygiene`, `changes`, `fast-typescript`, `fast-rust*`, `fast-windows*`, `fast-rust-golden`, `wire-budget`, `ci-pr-gate`).
  - Opt-in PR jobs (`pr-rust-test`, `pr-rust-clippy`, `pr-macos`, `pr-web`) run on `lidge`/`mac-studio` for same-repo PRs and fall back to hosted `ubuntu-latest`/`macos-15` for fork and Dependabot PRs.
  - `apps/web/vitest.config.ts` holds 1,700 unit specs (68 mirrored in `COMPILED_UNIT_TESTS`), 329 browser specs (`browser`), 13 `*.performance.browser.test.tsx` (`browser-perf`), and 4 `*.perf.test.ts` (`perf`).
- Rejected alternative (`RESEARCH-GATE-01`): invoking `vitest --changed HEAD^1` / `vitest related` directly in CI fails on shallow triple-dot checkouts, incurs full Vite graph transformation across 2,000+ specs on cold CI, misses ~100 `fs.readFileSync` CSS/token guard tests, and blows up on `forceRerunTriggers` (`package.json`) without caps.

## Decisions
- **Deterministic changed Web test selector (`scripts/ci-select-web-tests.py`)**: Pure Python 3 stdlib using two-dot `git diff --name-only HEAD^1 HEAD` (`fetch-depth: 2`), 1–2 hop static reverse-import graph (`~/` alias, relative paths, `@goat2/*` workspace packages), 2-level feature directory mapping (no root `src/` wildcarding), CSS `fs.readFileSync` guard mapping, `browser-perf` exclusion, browser cap (`<= 30` ranked by tier), unit escalation to 3-shard full (`> 150` files), and fail-open to full on web infra changes (`vitest.config.*`, `vite.config.*`, setupFiles, lockfiles).
- **Single Stage 2 opt-in label `ci:train` in `.github/workflows/ci.yml`**:
  - Rust changes -> existing changed-crate `pr-rust-test` slice (`scripts/ci-select-rust-crates.py`).
  - Web/UI changes -> `pr-web` (`build-desktop` + `unit-changed`, or 3 shards on escalation) + new `pr-web-browser` job (`PR Web browser (opt-in)`, distinct from `REQUIRED_CI_JOBS` `Web browser`, excluding `browser-perf`, fork/Dependabot routed to `ubuntu-latest`).
  - macOS / Swift / install-script / macOS-tested crate changes -> `pr-macos`.
  - Shared core changes (`crates/goat2-contracts/**`, `packages/contracts/**`, `packages/contracts-rs/**`, `Cargo.toml`, `Cargo.lock`, `rust-toolchain*`, `package.json`, `pnpm-lock.yaml`, `pnpm-workspace.yaml`, `.github/workflows/ci.yml`, core CI routing scripts) -> automatic escalation to full PR matrix (`ci:full` equivalent).
  - `PR Fast Gate` (`ci-pr-gate`) enforces that every activated job succeeded (not skipped/cancelled/failed).
- **Policy documentation**: Updated `AGENTS.md`, `docs/RELEASE.md`, and `docs/operations/landing-speed.md` with the 3-stage Batch/Train merge policy and direct-merge exceptions (docs-only, urgent hotfixes, CI repairs).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `feat/ci-train-batch-merge-flow` | lane (`thr_2c33188d9bc5409fb3b3773178b7e838`) | `.github/workflows/ci.yml`, `scripts/ci-select-web-tests.{py,test.py}`, `scripts/ci-train-routing.test.ts`, policy docs | pending commit (2026-12-29) |

## Verification Proofs
- Updated after final verification and C-Gate review before packaging.
- `NOT RUN:` Live GitHub Actions `ci:train` PR run (branch is not pushed to `origin` per coordinator delivery contract; verified locally via extracted workflow script harnesses, YAML parse, pin check, ratchets, parity, and discipline checks).

## Open Gaps
- None. Coordinator owns push, PR creation, live `ci:train` verification, and merge.

# Stage 2 `ci:train` Batch/Train Merge Flow

## Goal
Implement the JUN-approved 3-stage Batch/Train merge policy for `goat2` so individual PRs stop regressing `lane=full` before releases while keeping Stage 1 individual PRs fast and Stage 2 train PRs focused on changed areas.

## Baseline & Audit Evidence
- Baseline commit: `f975487d03994207c018641fea4294648965e16a` (`origin/goat2`, 2026-12-29).
- Observed in `.github/workflows/ci.yml`:
  - Stage 1 fast checks run on hosted `ubuntu-latest` (`hygiene`, `changes`, `fast-typescript`, `fast-rust*`, `fast-windows*`, `fast-rust-golden`, `wire-budget`, `ci-pr-gate`).
  - Opt-in PR jobs (`pr-rust-test`, `pr-rust-clippy`, `pr-macos`, `pr-web`) run on `lidge`/`mac-studio` for same-repo PRs and fall back to hosted `ubuntu-latest`/`macos-15` for fork and Dependabot PRs.
  - `apps/web/vitest.config.ts` holds 1,700 unit specs (68 mirrored in `COMPILED_UNIT_TESTS`), 329 browser specs (`browser`), 13 `*.performance.browser.test.tsx` (`browser-perf`), and 4 `*.perf.test.ts` (`perf`).
- Rejected alternative (`RESEARCH-GATE-01`): invoking `vitest --changed HEAD^1` / `vitest related` directly in CI fails on shallow triple-dot checkouts, incurs full Vite graph transformation across 2,000+ specs on cold CI, misses ~100 `fs.readFileSync` CSS/token guard tests, and blows up on `forceRerunTriggers` (`package.json`) without caps.

## Decisions
- **Deterministic changed Web test selector (`scripts/ci-select-web-tests.py`)**: Pure Python 3 stdlib using two-dot `git diff --name-only HEAD^1 HEAD` (`fetch-depth: 2`), 1–2 hop static reverse-import graph (`~/` alias, relative paths, `@goat2/*` workspace packages), 2-level feature directory mapping (no root `src/` wildcarding), CSS `fs.readFileSync` guard mapping, `browser-perf` exclusion, browser cap (`<= 30` ranked by tier), unit escalation to 3-shard full (`> 150` files), and fail-open to full on web infra changes (`vitest.config.*`, `vite.config.*`, setupFiles, `exfilTrapCommands.ts`, `stunListenerCommands.ts`, `tsconfig.base.json`, lockfiles).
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
| `feat/ci-train-batch-merge-flow` | lane (`thr_2c33188d9bc5409fb3b3773178b7e838`) | `.github/workflows/ci.yml`, `scripts/ci-select-web-tests.{py,test.py}`, `scripts/ci-train-routing.test.ts`, `scripts/ci-wire-budget-gate.test.ts`, policy docs | `fee547c173faa744beed390f5b49a784dd0e8f15` + P2 polish follow-up commit (2026-12-29) |

## Verification Proofs
- Independent C-Gate review (`thr_aeb456cd611989815c260606df578994`, Gemini Neon high): `APPROVE` (0 P0, 0 P1), including `actionlint -shellcheck="$(which shellcheck)" .github/workflows/ci.yml` PASS (0 errors). Two non-blocking P2 polish items applied in follow-up commit (`pr-web-browser` step condition and `exfilTrapCommands`/`stunListenerCommands`/`tsconfig.base.json` in `WEB_INFRA_RE`).
- `ruby -ryaml -e 'YAML.safe_load_file(".github/workflows/ci.yml")'` -> PASS (`YAML valid`).
- `python3 scripts/check-workflow-pins.py` -> PASS (27 files, every `uses:` ref pinned).
- `python3 scripts/ci-select-web-tests.test.py` -> PASS (12/12).
- `python3 scripts/ci-rust-tests.test.py` -> PASS (9/9).
- `python3 scripts/ci-select-rust-crates.test.py` -> PASS (40/40).
- `python3 scripts/ci-fast-check.test.py` -> PASS (18/18).
- `node --test scripts/ci-train-routing.test.ts scripts/ci-wire-budget-gate.test.ts scripts/goat2-release.test.ts scripts/ci-windows-tests.test.ts scripts/check-discipline.test.ts .github/scripts/windows-release-cache.test.cjs .github/scripts/fast-check-cache.test.cjs` -> PASS.
- `node --test --test-name-pattern='all workflows|ci\.yml|setup-cargo-xwin|windows-sdk-cache|wire-budget|native|jobs that can run|pr-cache-cleanup|hardcodes|lidge slot' scripts/check-ci-cache-policy.test.ts` -> PASS.
- `node scripts/check-discipline.ts` -> PASS (`0 finding(s)`).
- `pnpm check:ratchets` -> PASS.
- `pnpm check:parity` -> PASS (`0 finding(s)`).
- `git diff --stat origin/goat2 -- crates/goat2-host-core/src` -> empty (+0L).
- `NOT RUN:` Live GitHub Actions `ci:train` PR run (branch is not pushed to `origin` per coordinator delivery contract; verified locally via extracted workflow script harnesses, `actionlint`, YAML parse, pin check, ratchets, parity, and discipline checks); full Chromium execution of `pr-web-browser` (verified single-file Vitest invocation `vitest run --project unit --project unit-compiled --passWithNoTests src/coreParity.test.ts`).

## Open Gaps
- None. Coordinator owns push, PR creation, live `ci:train` verification, and merge.

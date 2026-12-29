# Faster Stage 1 Fast CI (Wall-Clock & Runner Budget)

## Goal

Optimize Stage 1 PR Fast CI (`.github/workflows/ci.yml`) from **8–10.5 min wall-clock / 11–13 hosted runners** down to **<= 2–3 min wall-clock / 4–5 hosted runners** (saving 6–8 hosted runners and ~60–75% of Stage 1 runner-minutes per PR) without weakening Stage 1 compile/typecheck/hygiene safety, without touching `lidge` slots, and while keeping external fork and Dependabot PRs 100% isolated on GitHub-hosted `ubuntu-latest` runners.

Work class: **C4** (CI workflows + security/runner-isolation boundary).

## Research Record (`RESEARCH-GATE-01`)

Two read-only research lanes ran in parallel prior to planning:

| Lane | Question | Handle | Summary |
| --- | --- | --- | --- |
| 1 (Alternatives) | Best practices & alternatives to reach <= 2–3 min wall-clock while minimizing runner count across Rust, Windows, TS, and Hygiene | `thr_f9f9abc9923c3b8403f178b525347c51` | Recommended 1A (1 hosted runner `--lib --bins` on Stage 1, full `--all-targets` on `ci:train`), 2A (gate Stage 1 Windows to 0–1 runner on Windows/cfg/OS-API/deps; always on `ci:train`), 3A (single-pass `maskRust` + in-job 2-track concurrency in 1 TS runner, no `.tsbuildinfo` cache to protect the 10 GB Actions cache cap), 4A (in-job path-gating of 3 slow Hygiene self-test suites). |
| 2 (Counter-evidence) | Security invariants, slip-through risks, and contract-test traps | `thr_accb60e731c09c7c85c1aebf3ce70ff5` | Flagged: `goat2-release.test.ts:806-876` pins hosted-only `ubuntu-latest` + exact `Repo Hygiene` `if:` + `fast-*-more` job presence; `--lib --bins` must revert to `--all-targets` on `ci:train` so reverse-dep tests cannot slip through; Windows gating must also match `std::os::unix`/`libc`/OS ext traits in diffs and always run on `ci:train`; pure-Rust PRs must keep `ts=true` so `check:ratchets` always runs. |

### Alternatives Compared

- **TypeScript parallelism:** Splitting `Fast TypeScript checks` into multiple runners vs optimizing `check:ratchets` + 2-track concurrency inside 1 runner. Chose **1 runner** (no extra runners, ~3x faster on Web PRs, ~10x faster on pure-Rust PRs).
- **TypeScript `.tsbuildinfo` Actions cache:** Adding a hosted `.tsbuildinfo` cache vs skipping it. Chose **no new Actions cache** to avoid churning the 10 GB repository cache budget (`scripts/check-ci-cache-policy.test.ts`).
- **Stage 1 Rust runner placement:** Moving trusted PRs to self-hosted `lidge` vs keeping Stage 1 100% on `ubuntu-latest` with `--lib --bins` on 1 runner. Chose **100% `ubuntu-latest`** (preserves `goat2-release.test.ts` invariant, keeps `lidge` slots dedicated to `ci:train` / `lane=full` / releases, and keeps fork/Dependabot isolation airtight).

## Baseline & Audit Evidence

Base: `origin/goat2` at `4667088624a` (includes `#7770` Stage 2 `ci:train`).

### Measured CI Baseline (PR #7767 run `52455733961` & PR #7770 run `52458336637`)

- `Fast Rust check` (4–5 runners): **506–633 s** (`Check affected Rust targets`: 477–581 s across `crates`, `other`, `host-1`, `host-2`, plus `contracts` when affected) — compiling all 198+ `goat2-host` integration tests and `#[cfg(test)]` targets on every Stage 1 PR.
- `Fast Windows Rust check` (4–5 runners): **393–498 s** on EVERY Rust PR even when zero Windows/platform code or manifests changed.
- `Fast TypeScript checks` (1 runner, all serial): **505 s** (`Typecheck every package`: 196 s where `@goat2/web` waited 54 s behind 18 packages then ran 142 s solo; `Check static quality ratchets`: **186 s**; `@goat2/client` + web core parity: 54 s; `Check the web entry bundle`: 17 s). Ran full TS/Web checks even on pure-Rust PRs like `#7767`.
- `Repo Hygiene` (1 runner): **201 s**, of which **139 s** was three unconditional script self-test suites (`installer-ed25519` 88 s, release preflight 33 s, `ademark`/compile-cache 18 s).

### Local Root-Cause Profile of `pnpm check:ratchets`

- Measured locally before fix: **116.73 s** (`measureRepoRatchets`: 101.79 s across 14,124 files).
- Per-analyzer breakdown showed **~69 s** (84% of the per-file loop) came from `maskRust()` in `scripts/lib/ratchet-source.ts`:
  - Called `text.slice(i)` twice per character (O(N²) copying on 6,179 `.rs` files),
  - Allocated `text.split("")` per call,
  - Re-ran 7–10× per `.rs` file across `analyzeRustSource`, `rustModuleDeclarations`, `windowsSpawnFindings`, `windowsReadonlySyncFindings`, `windowsSplitPathsFindings`, and `analyzeOsSideEffects` with zero memoization.
- Additionally, `scripts/check-ratchets.ts` ran all 6 companion checks serially via `spawnSync` after `measureRepoRatchets`.
- Measured locally after fix: per-file loop dropped **82.3 s -> 15.33 s (5.4x faster)** (`rust`: 40.72 s -> 2.66 s, **15.3x**; `winSync`: 12.52 s -> 1.49 s, **8.4x**; `ts`: 7.74 s -> 3.70 s, **2.1x**); full `pnpm check:ratchets` dropped **116.73 s -> 36.04 s (3.24x faster)** with 100% identical ratchet counts.

## Decisions

1. **Ratchet engine & runner speedup (`scripts/lib/ratchet-source.ts`, `scripts/lib/ratchets.ts`, `scripts/check-ratchets.ts`):**
   - Rewrote `maskRust` to O(N) chunked scanning with `charCodeAt` fast-paths (zero per-character `text.slice(i)`), added a 1-entry per-file cache for `maskRust`/`rustTestItemSpans`/`rustProductionMask`/`rustProductionCode`, fast-pathed `collectSuppressionFindings` when no `@ts-*`/`*lint-disable` token is present, shared a single `ts.createSourceFile` between `analyzeSource` and `analyzePlaceholderSource`, and launched the 6 companion sub-checks concurrently while `measureRepoRatchets` runs on the main thread.
2. **Stage 1 single-runner `--lib --bins` Rust check (`scripts/ci-select-rust-crates.py`, `scripts/ci-fast-check.sh`, `.github/workflows/ci.yml`):**
   - Added `--target-scope {all-targets,lib-bins}` (`TARGET_SCOPE` env var).
   - Stage 1 normal PRs run 1 hosted `fast-rust` runner (`--lib --bins` + `cargo fmt --check`, plus crate/CI meta checks when `Cargo.toml` or `scripts/ci-*` changed) and skip `fast-rust-more` (`rust_more=false`, saving 3–4 runners).
   - Stage 2 `ci:train`, `ci:rust-full`, `ci:full`, `push`, and `workflow_dispatch lane=fast` keep full multi-part `--all-targets` across `fast-rust` + `fast-rust-more` so zero test-target or reverse-dep breakage can land on `goat2`.
3. **Stage 1 Windows cross-check gating (`.github/workflows/ci.yml`):**
   - Added `changes.outputs.windows_rust` and `windows_rust_more`.
   - Stage 1 normal PRs run `fast-windows` (1 runner, `--lib --bins`) ONLY when Windows/platform paths, platform `cfg(...)` / `std::os::unix` / `libc` / `windows_sys` / OS ext traits in `crates/`, or `rust_deps_changed` (`Cargo.toml`/`Cargo.lock`/toolchain) change; ~80–85% of Stage 1 Rust PRs save **4–5 hosted runners** completely.
   - Stage 2 `ci:train`, `ci:rust-full`, `ci:full`, `push`, and `workflow_dispatch lane=fast` ALWAYS run full multi-part `--all-targets` Windows cross-checks (`windows_rust=true`, `windows_rust_more=true`).
4. **Single-runner concurrent `Fast TypeScript checks` (`.github/workflows/ci.yml`):**
   - Kept `ts=true` on pure-Rust PRs so `check:ratchets` + `verify-electron-fuses` + `oxlint` always run, while `ts_code=false` skips unrelated TS typechecks and web bundle/parity suites.
   - Added `ts_web` scoping so non-web packages (`chrome-extension`, `channels-bridge`, `browser-core`, `oxlint-plugin`) skip `@goat2/web` `tsc` and entry-bundle checks.
   - When `ts_code=true` & `ts_web=true`, runs Track A (`@goat2/web` `typecheck`, starting immediately at t=0) concurrently with Track B (non-web `typecheck`, `check:ratchets`, fuses, `oxlint`, `@goat2/features`, `@goat2/client` + `@goat2/motion` + web core parity, `check-entry-bundle`) inside the same 1 hosted runner with explicit exit-code aggregation.
5. **Repo Hygiene step-level self-test path-gating (`.github/workflows/ci.yml`):**
   - Preserved `hygiene` job `if:` and all live repo scanners (`host-size.ts diff`, testkit links, surface parity, frontend layers, web-flat, diff discipline, workflow pins, CI policy tests) 100% always-on.
   - Path-gated the 3 heavy self-test suites (~139 s) on Stage 1 PRs (`Classify Repo Hygiene self-test scope`), failing open to run all 3 on `ci:train`, `ci:full`, `push`, `workflow_dispatch`, or diff errors.
6. **Airtight `PR Fast Gate` (`ci-pr-gate`):**
   - Independently enforces `RUST_NEEDED`, `RUST_MORE_NEEDED`, `WINDOWS_RUST_NEEDED`, `WINDOWS_RUST_MORE_NEEDED`, `TS_NEEDED`, `GOLDEN_NEEDED`, `WIRE_NEEDED`, and all `PR_*_NEEDED` flags; any failure or cancellation in any job still fails the gate.

## Before vs Expected After (Stage 1 PR)

| PR Type | Wall-Clock Before | Expected Wall-Clock After | Runners Before | Runners After | Est. Runner-Min Before -> After |
| --- | --- | --- | --- | --- | --- |
| Pure Rust PR (e.g. `#7767`, scoped 16 crates) | 10m33s (633s) | **~2m00s – 2m45s** | 11 (13 w/ contracts) | **4** (`changes`, `hygiene`, `fast-ts`, `fast-rust`, + `ci-pr-gate`) | ~72 min -> **~5 min** (-93%) |
| Rust PR w/ Windows/`cfg`/manifest diff | 10m33s (633s) | **~2m30s – 3m30s** | 11–13 | **5** (+ 1 `fast-windows`) | ~72 min -> **~8 min** (-89%) |
| Pure Web / TS PR (`apps/web/**`) | 8m25s (505s) | **~2m50s – 3m10s** | 4 | **4** (same 1 TS runner) | ~12.5 min -> **~4.5 min** (-64%) |
| Non-web TS PR (`chrome-extension`, `channels-bridge`) | 8m25s (505s) | **~1m15s – 1m30s** | 4 | **4** | ~12.5 min -> **~2.5 min** (-80%) |
| Stage 2 `ci:train` PR (before merge to `goat2`) | Full train | Full `--all-targets` Linux + Windows + changed test slices | Full train | Unchanged (full safety preserved) | Unchanged |

*(Counts above include `Detect changed areas`, `Repo Hygiene`, `PR Fast Gate` (~3 s) alongside the active check jobs.)*

## Active Branches/SHAs

| Branch | Scope | Base -> Tip SHA (date) |
| --- | --- | --- |
| `perf/faster-stage1-fast-ci` | `.github/workflows/ci.yml`, `scripts/check-ratchets.ts`, `scripts/lib/ratchet-source.ts`, `scripts/lib/ratchets.ts`, `scripts/ci-select-rust-crates.py`, `scripts/ci-fast-check.sh`, CI contract tests | `4667088624a` -> `6384b9702f8` + devlog stamp (2026-12-29) |

## Verification Proofs

- Independent C-Gate review (`thr_83b9d9355bf5eb393676bb08de51669a`, Gemini Neon high):
  - Round 1 (`8b0cec686d6`): `REQUEST_CHANGES` (`0 P0`, `1 P1` SIGPIPE on `git diff | grep -Eq` under `pipefail` for >64 KiB diffs, `3 P2`, `1 P3`); also differentially verified `maskRustUncached` across 24 synthetic adversarial cases + all 9,297 `.rs` files in the repo (**0 diffs**).
  - Round 2 (`6384b9702f8`): **`APPROVE` (`0 P0`, `0 P1`, `0 P2/P3`)** after fixing all 5 items with regression tests.
- `ruby -ryaml -e 'YAML.safe_load_file(".github/workflows/ci.yml")'` -> PASS (`YAML valid`).
- `actionlint -shellcheck="$(command -v shellcheck)" .github/workflows/ci.yml` -> PASS (0 errors/warnings).
- `python3 scripts/check-workflow-pins.py` -> PASS (27 files, every `uses:` ref pinned).
- `python3 scripts/ci-select-rust-crates.test.py` -> PASS (40/40).
- `python3 scripts/ci-fast-check.test.py` -> PASS (20/20).
- `python3 scripts/ci-rust-tests.test.py` -> PASS (9/9).
- `python3 scripts/ci-select-web-tests.test.py` -> PASS (12/12).
- `node --test scripts/ci-train-routing.test.ts scripts/ci-wire-budget-gate.test.ts scripts/goat2-release.test.ts scripts/ci-windows-tests.test.ts scripts/check-discipline.test.ts scripts/check-workflow-pins.test.mjs .github/scripts/windows-release-cache.test.cjs .github/scripts/fast-check-cache.test.cjs` -> PASS (86/86).
- `node --test --test-name-pattern='all workflows|ci\.yml|setup-cargo-xwin|windows-sdk-cache|wire-budget|native|jobs that can run|pr-cache-cleanup|hardcodes|lidge slot' scripts/check-ci-cache-policy.test.ts` -> PASS (14/14).
- `pnpm check:ratchets` -> PASS (**36.04 s** locally vs **116.73 s** before fix, **3.24x** faster; per-file scan loop **82.3 s -> 15.33 s**, **5.4x** faster; zero ratchet count drift).
- `pnpm check:parity` -> PASS (`0 finding(s)`).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (`0 finding(s)`).
- `git diff --stat origin/goat2 -- crates/goat2-host-core/src` -> empty (`+0L`).

## Open Gaps

- `NOT RUN:` Live GitHub Actions PR run on `ubuntu-latest` (branch is delivered as a git bundle per coordinator contract; workflow scripts and routing harnesses verified locally via `actionlint -shellcheck`, Ruby YAML parser, pin checker, Python/Node contract suites, `pnpm check:ratchets`, `pnpm check:parity`, and `check-discipline`).
- `NOT RUN:` Linux-only `find -perm /111` test in `scripts/check-ci-cache-policy.test.ts:105` (macOS BSD `find` lacks GNU `-perm /111`; `ci-lidge-target-cache.sh` was not modified).

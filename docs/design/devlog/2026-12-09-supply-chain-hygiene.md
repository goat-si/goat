# Supply-chain hygiene D1-D5: Actions SHA pins, cargo-xwin checksum, dead mobile deps, hc/ort inventory

Branch `goat2_supply-chain-hygiene` from `origin/goat2` `fa78adffd9`.

## Done

- **Actions pins.** 64 floating `uses:` refs in `.github/workflows/ci.yml`, `.github/workflows/v1-packages.yml` and
  `.github/actions/setup-cargo-xwin/action.yml` now name a 40-char commit SHA with a version comment. Each SHA is
  the commit its floating tag pointed to on 2026-12-09 (`gh api repos/<r>/commits/<tag>`), and the exact version tag
  at that commit comes from `git ls-remote --tags`:

  | action | was | pinned to |
  |---|---|---|
  | actions/checkout | v4 | `11d5960a` v4.4.0 |
  | actions/setup-node | v4 | `49933ea5` v4.4.0 |
  | actions/setup-go | v5 | `40f1582b` v5.6.0 |
  | actions/upload-artifact | v4 | `ea165f8d` v4.6.2 |
  | actions/cache | v4 | `0057852b` v4.3.0 |
  | pnpm/action-setup | v4 | `b906affc` v4.3.0 |
  | Swatinem/rust-cache | v2 | `d1527c8f` v2.9.3 |
  | dtolnay/rust-toolchain | master | `df2a88e9` (master tip, same pin goat2-release.yml already used) |

  Each of the 13 distinct SHAs now in `.github/` returns 200 from `gh api repos/<r>/commits/<sha>`, and the
  version comments on the pins that were already there match their tags.
- **Ratchet.** `scripts/check-workflow-pins.py` (python3 only) fails on any `uses:` that is not `./local`,
  `docker://...@sha256:`, or `owner/repo@<40 hex>` with a `# <version>` comment. Repo Hygiene runs it on
  every PR and push.
- **cargo-xwin.** Already verified: both install sites (`setup-cargo-xwin/action.yml`, `goat2-release.yml`)
  download v0.24.2 over HTTPS-only curl and run `sha256sum -c` before extracting. A fresh download on 2026-12-09
  hashes to the pinned `b17075336a26...337d`. No change needed.
- **Mobile dead deps.** `@clerk/expo` (and `@clerk/expo-native-components`, `expo-auth-session`) and the
  `goat-websocket` module were already removed by #4416 (`b919302ea7`). The package.json, pnpm-lock.yaml,
  pnpm-workspace.yaml and patches have 0 matches. The two remaining mentions in `apps/mobile` are an
  absence assertion (`app.config.test.ts:130`) and a comment (`SettingsRouteScreen.logic.ts:40`). Nothing to remove.

## Inventory (no change)

- **herdr-core `hc` 0.1.22**: pinned by version (`goat2-host-terminal` `HC_PINNED_VERSION`) and per-target SHA-256
  (`scripts/release/release-types.ts` `GOAT2_HC_PINS`, `scripts/build-dev-app.sh` macos-aarch64, fail-closed for
  unpinned targets). `fetch-server-runtime.ts` checks that the shipped version equals the host constant.
- **ort 2.0.0-rc.15** (`crates/goat2-memory`, default feature `semantic-onnx`, `download-binaries`): the crate is
  locked by its Cargo.lock checksum. Release server archives ship ONNX Runtime 1.31.1 from the NuGet package pinned with
  SHA-256 (`GOAT2_ORT_NUGET_PIN`). The build-time `download-binaries` fetch is ort-sys's own; a sidecar or
  load-dynamic split is out of scope for this hygiene slice.
- **cua-driver-contract**: git dependency at rev `f03270e1`, `publish = false` upstream, so it cannot move to
  crates.io. Left untouched (root `Cargo.toml` comment documents the path).

## Verification (2026-12-09, head of this branch)

- `python3 scripts/check-workflow-pins.py`: 8 files pinned; a scratch fixture with `@v4`, `@master`, a short SHA
  and an uncommented quoted SHA fails with 4 findings, and its `./local` and pinned refs pass.
- Every workflow and action file parses with `yaml.safe_load`; actionlint v1.7.11 (checksum-verified): 0 findings.
- `pnpm check:ratchets` pass, `python3 scripts/v1-lift.py --check` 0 problems, `node scripts/check-discipline.ts`
  0 findings.

NOT RUN: apps/mobile typecheck, `hermesRuntimeSafety.test.ts` and unit tests (`apps/mobile/package.json` unchanged).
NOT RUN: the workflows themselves on GitHub (fast CI on the PR covers Repo Hygiene).

## Follow-up 2026-12-10: committed regression test for the pin checker

Branch `goat2_supply-chain-pin-test` from `origin/goat2` `19bec1be90`.

- Re-audit at `19bec1be90`: `python3 scripts/check-workflow-pins.py` passes on 8 files; the only binary downloads in
  `.github/` (cargo-xwin v0.24.2 in `setup-cargo-xwin/action.yml` and `goat2-release.yml`, actionlint v1.7.11 in
  `workflow-lint.yml`) are HTTPS-only and `sha256sum -c` checked; `@clerk/expo` and `goat-websocket` have 0 matches
  in any `package.json`, `pnpm-workspace.yaml` or `pnpm-lock.yaml`. Nothing left to pin or remove.
- The 2026-12-09 checker proof was a scratch fixture. `scripts/check-workflow-pins.test.mjs` (`node --test`, Node 20+,
  no packages) now commits it: 19 cases over temp repos plus one on the real repository, covering floating tags and branches with and without a
  comment, short and uppercase SHAs, missing or empty version comments, quoted refs and keys, docker images without a
  digest, unreadable expressions, `.yaml` workflows and nested composite actions, plus the real repository.
- Repo Hygiene runs it in a "Test the workflow pin checker" step after the checker, behind a pinned
  `actions/setup-node` (26.12.1, no cache): the job can run on a lidge slot (`FAST_CI_LIDGE`) with no system `node`
  on PATH (A-Gate P1, Grok 4.7 xhigh).
- Proof the test bites: with `PINNED` loosened to `@.+$` it fails 4 cases (floating tag and branch with a comment,
  short SHA, uppercase SHA); restored, 20/20 pass.

Verification (2026-12-10, this branch): test 20/20, `pnpm check:ratchets` pass, `python3 scripts/v1-lift.py --check`
0 problems, `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings, actionlint on `ci.yml` 0 findings.

NOT RUN: apps/mobile typecheck and tests (no mobile file changed). NOT RUN: Repo Hygiene on GitHub (fast CI on the PR).

## Re-audit 2026-12-10: D1-D5 closed, ort-sys download is hash-checked

Audit of `origin/goat2` `bb05b80220` over all four D1-D5 items. Nothing is left to change in code, workflows or
manifests; this entry records the re-audit and corrects the ort note above.

| item | state at `bb05b80220` |
|---|---|
| git+ in Cargo.lock | one: `cua-driver-contract` at full rev `f03270e1` (`git ls-remote` on the public repo resolves it). It stays a git dependency until goat-cu publishes the crate; the steps are in the root `Cargo.toml` comment. |
| Actions pins | `python3 scripts/check-workflow-pins.py`: 8 files, every `uses:` pinned; its test 20/20. |
| binary downloads in `.github/` | cargo-xwin v0.24.2 (`setup-cargo-xwin/action.yml`, `goat2-release.yml`) and actionlint v1.7.11 (`workflow-lint.yml`): HTTPS-only curl, then `sha256sum -c`. |
| binary downloads in `scripts/` used by CI and release | `release/setup-zigbuild.sh`, `release/ensure-gh.sh`, `fetch-cua-driver.sh` (plus SHA256SUMS and SLSA), `release/fetch-server-runtime.ts` (hc, Node, ONNX Runtime NuGet) and `build-dev-app.sh` (hc) all compare against a pinned SHA-256 and refuse a mismatch or an unpinned target. `install-goat2-server.sh` verifies each archive against the release's SHA256SUMS. |
| mobile dead deps | `@clerk/expo` and `goat-websocket`: 0 matches in any `package.json`, `pnpm-lock.yaml` or `pnpm-workspace.yaml`. |
| herdr-core `hc` | 0.1.22, per-target SHA-256 pins unchanged (see Inventory). |
| ort `download-binaries` | see below. |

- **ort-sys verifies its own download.** ort-sys 2.0.0-rc.15 (locked by its crates.io checksum in `Cargo.lock`)
  ships `build/download/dist.tsv`, a table of URL and SHA-256 for each target and feature set. Its build script
  streams the archive through a SHA-256 reader (`build/download/verify.rs`) and, on a mismatch, logs the error and
  returns without moving the files into its cache or emitting link paths (`build/main.rs`), so the build fails at
  link time and nothing unverified is linked. Its pin is therefore the
  crate version itself. Release server builds use `semantic-onnx-dynamic` (`ort/load-dynamic`) and ship the
  NuGet ONNX Runtime pinned by `GOAT2_ORT_NUGET_PIN`. `ORT_SKIP_DOWNLOAD` / `ORT_LIB_PATH` would replace the fetch
  with a repo-pinned library; that is a build change for a later slice, not hygiene.

Verification (2026-12-10, `bb05b80220` plus this entry): pin checker pass and its test 20/20,
`pnpm check:ratchets` pass, `python3 scripts/v1-lift.py --check` 0 problems,
`node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

NOT RUN: `cargo check --workspace` and `pnpm -r typecheck` (no Cargo or package file changed).


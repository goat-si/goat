# Dependabot: weekly grouped updates with a zero-commit pause

## Goal
Rust, pnpm, Go and GitHub Actions dependencies on `goat2` stay current through weekly grouped Dependabot PRs that
never flood PRs or Actions minutes, never split the Expo 58 / React Native 0.88 / React 19.3 set, and can be paused
instantly without a commit.

## Baseline & Audit Evidence
- Baseline `origin/goat2` `eb5dc02e0d` (2026-12-12). No `.github/dependabot.yml` existed (observed).
- Manifests (observed): root Cargo workspace + `Cargo.lock` (`uniffi =0.31.0` only in the excluded
  `vendor/cua-driver-contract`, resolved through the root lockfile); one pnpm workspace (`pnpm@12.14.0`, catalog,
  ~80 Expo/RN `overrides`, version-keyed `patchedDependencies`); two Go modules, `pen/go.mod` and
  `apps/mobile/modules/goat-pen/go/go.mod`; composite action `.github/actions/setup-cargo-xwin`.
- Repo state (observed with gh): default branch `goat2`; no `dependencies` label; Dependabot security updates off.
- GitHub docs (reported, 2026-12-12): `cooldown.default-days` is valid (1-90, default 3) and does not delay security
  updates; pnpm 12 and catalogs are supported; a dependency joins only the first matching group; Dependabot creates its
  default labels but silently drops missing custom labels; a Dependabot-triggered `pull_request` run gets a read-only
  token that `permissions` can raise, and `vars` are available; GitHub has no settings switch that stops version
  updates while the config file exists (`open-pull-requests-limit: 0` is the documented stop).

## Decisions
- Owner-approved via the coordinator thread: plain `pull_request` policy workflow (never `pull_request_target`, no
  checkout, `pull-requests: write` on the one job); default labels; pause by `DEPENDABOT_PAUSED`, hard stop by
  `open-pull-requests-limit: 0`; ignore every Expo, React, React Native core update, `react-native-*` minor/major, the
  `file:` tarballs, and every package pnpm forces (`overrides`) or patches (`patchedDependencies`).
- Lane choice: semver-major updates are ignored for cargo and npm (owner-led migrations), so every PR is grouped and
  the open-PR limits are never used up by single major bumps. GitHub Actions majors stay in the one weekly group.
- The pause condition is on every PR job a Dependabot PR can start: `ci.yml` (`hygiene`, `changes` and therefore
  every fast job, `ci-pr-gate`), `pr-evidence.yml`, `client-packages.yml`, `workflow-lint.yml`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `chore/dependabot-weekly-grouped` | Dependabot lane | config, policy workflow, pause conditions, ops doc | see PR |

## Verification Proofs
- actionlint 1.7.11 (the `workflow-lint.yml` version, darwin build) over `.github/workflows`: exit 0, no findings.
- `python3 scripts/check-workflow-pins.py`: every `uses:` pinned; `node --test scripts/check-workflow-pins.test.mjs` green.
- `.github/dependabot.yml` against SchemaStore `dependabot-2.0.json` (draft-07, ajv-cli 5): valid; a copy with
  `default-days: "x"` and `interval: hourly` fails, so the check bites.
- NOT RUN: a live Dependabot run on `goat2` (needs the merge); a paused Dependabot PR being closed by the policy job
  (needs a real Dependabot PR with `DEPENDABOT_PAUSED=true`).

## Open Gaps
1. After merge, check Insights -> Dependency graph -> Dependabot for parse errors and the first Monday run.
2. Known upstream risk: dependabot-core#16311 (pnpm catalog lockfile can fail `--frozen-lockfile`); a red npm PR from
   that is closed, not fixed by hand.
3. Dependabot PRs that touch `apps/mobile/package.json` still need the simulator screenshot PR Evidence asks for.

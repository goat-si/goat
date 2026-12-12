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
- Lane choice: semver-major updates are ignored for cargo, npm and Go (owner-led migrations), so every PR is grouped
  and the open-PR limits are never used up by single major bumps. GitHub Actions majors stay in the one weekly group.
- Review round 1 (Opus 5.5, P1): Dependabot reads 0.x versions as major.minor.patch, so 0.12 -> 0.13 is a "minor"
  update that Cargo treats as breaking. Fixed: cargo-patch and cargo-minor are separate groups, minor bumps are ignored
  for the 44 direct dependencies required at 0.x (generated from `cargo metadata --no-deps`), and `uniffi` is ignored
  (it moves only with a vendor/cua-driver-contract refresh) instead of grouped.
- Review round 1 P2s taken (Opus 5.5, Terra): ignore `effect`, `@effect/*`, `@react-navigation/*`, `vite-plus`,
  `react-native-worklets` and `@types/react*` minor/major; gomod `allow: dependency-type: all` so the goat-pen bridge's
  indirect requirements keep up with /pen; Go majors ignored; Dependabot PRs never use the self-hosted lidge runners
  (the fork rule in `runs-on` now also excludes `dependabot[bot]`); the docs no longer promise that closed grouped PRs
  always come back and give the fallback.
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
2. Known upstream risk: dependabot-core#16311 (pnpm catalog lockfile can fail `--frozen-lockfile`); drop the
   offending update with `@dependabot ignore <package>` (closing the grouped PR alone brings it back next week).
3. Dependabot PRs that touch `apps/mobile/package.json` still need the simulator screenshot PR Evidence asks for.
4. After the first run, confirm how a group spanning several directories (Go, Actions) is split into PRs, and that
   closed grouped updates come back after a pause is lifted (docs/operations/dependabot.md gives the fallback).
5. No CI job builds `apps/mobile/modules/goat-pen/go`; a Go PR for `/pen` and one for the bridge can arrive
   separately (cross-directory grouping needs `group-by: dependency-name`, one PR per dependency). Land them together;
   a read-only bridge build check in CI is the follow-up.
6. The 0.x and `=` pin lists in `.github/dependabot.yml` are generated by hand; a crate added later is not covered
   until someone reruns the commands there.

Review round 2 (Terra, Opus 5.5): no P0/P1. Taken: ignore the three `=`-pinned crates (agent-client-protocol, openraft,
rquickjs; Opus), corrected cargo group comment and regenerate commands (Opus), replaced the unlisted
`@dependabot reopen` with GitHub's Reopen button and documented paired Go PRs (Terra).

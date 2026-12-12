# Dependabot

`.github/dependabot.yml` keeps the Rust (`/`), pnpm (`/`), Go (`/pen`, `/apps/mobile/modules/goat-pen/go`) and
GitHub Actions dependencies current on `goat2`. It runs once a week (Monday 09:00 KST), opens grouped PRs only (at most
2 open per ecosystem, 3 for npm) and waits 7 days after a release before proposing it.

CI on a Dependabot PR is opt-in. When it opens or is rebased, every job in `ci.yml`, `client-packages.yml`,
`wire-budget.yml`, `pr-evidence.yml` and `workflow-lint.yml` is skipped in 0s, so no runner starts. To check one,
a maintainer adds the label `ci:run` (the fast subset any Ready PR gets) or `ci:full` (every PR slice); adding the
label starts the runs, and later pushes run again while the label stays. These runs always use GitHub-hosted runners,
never lidge or mac-studio, and full CI stays manual (`scripts/ci-full.sh`). A skipped check shows as passed, so add
`ci:run` and wait for it before landing a Dependabot PR.

| Action | How | Commit? |
|---|---|---|
| Pause | `gh variable set DEPENDABOT_PAUSED -b true -R goat-si/goat` | no |
| Resume | `gh variable set DEPENDABOT_PAUSED -b false -R goat-si/goat` | no |
| Hard stop | `open-pull-requests-limit: 0` on every block of `.github/dependabot.yml` | yes |

While paused, `.github/workflows/dependabot-policy.yml` closes each Dependabot PR that opens, reopens or is rebased,
with a comment, and the five workflows above skip their jobs for it even with `ci:run` or `ci:full`. GitHub has no
settings switch that stops version updates while the config file exists, so Dependabot keeps running
its weekly job and its new PRs are closed again each Monday. A Dependabot PR already open when you pause stays open
until its next rebase (close it by hand if you want it gone); reopening one by hand while paused closes it again. If
Dependabot security updates are turned on later, the pause closes those PRs too.

After resuming, expect fresh grouped PRs from the next weekly run (closing a grouped PR adds no ignore rule). If an
update does not come back, reopen its closed PR with GitHub's Reopen button or start a run from Insights -> Dependency
graph -> Dependabot.

The two Go modules can get separate PRs for the same update (`/pen` and the mobile bridge, which requires Pen's
modules indirectly). Land them together so the bridge's `go.mod` never falls behind Pen.

Not proposed by Dependabot, by design:

- major versions in cargo, npm and Go (owner-led migrations), and minor bumps of the Rust crates required at `0.x`,
  which Cargo treats as breaking (the list in `.github/dependabot.yml`); GitHub Actions majors do come, in the weekly
  Actions PR;
- `uniffi`, which moves only with a `vendor/cua-driver-contract` refresh;
- the Expo SDK / React Native / React set (one manual SDK bump; `react-native-*` patch releases still come in the
  `expo-and-react-native` group), the local `file:` tarballs, `effect` / `@effect/*` (they follow goat-si/goat's
  catalog), `@react-navigation/*`, and packages that `pnpm-workspace.yaml` forces with `overrides` or patches with
  `patchedDependencies` (update those by hand with their patch).

Lift an `ignore` entry in `.github/dependabot.yml` to let one through. To drop one update from a red grouped PR,
comment `@dependabot ignore <package>` on it (closing the PR alone only brings it back next week).

A Dependabot PR that changes `apps/mobile/package.json` still needs the Release Hermes simulator boot proof the PR
Evidence check asks for (AGENTS.md section 8) on its final head before it lands.

Land grouped `Cargo.lock` PRs together in a quiet window, with no lane sprint running: a new lockfile changes every
`rust-cache` key, so lidge's Rust jobs fall back to older caches and rebuild the changed dependencies.

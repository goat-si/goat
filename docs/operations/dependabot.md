# Dependabot

`.github/dependabot.yml` keeps the Rust (`/`), pnpm (`/`), Go (`/pen`, `/apps/mobile/modules/goat-pen/go`) and
GitHub Actions dependencies current on `goat2`. It runs once a week (Monday 09:00 KST), opens grouped PRs only (at most
2 open per ecosystem, 3 for npm) and waits 7 days after a release before proposing it. Dependabot PRs get the fast CI
subset like any other PR, always on GitHub-hosted runners; full CI stays manual (`scripts/ci-full.sh`).

| Action | How | Commit? |
|---|---|---|
| Pause | `gh variable set DEPENDABOT_PAUSED -b true -R goat-si/goat` | no |
| Resume | `gh variable set DEPENDABOT_PAUSED -b false -R goat-si/goat` | no |
| Hard stop | `open-pull-requests-limit: 0` on every block of `.github/dependabot.yml` | yes |

While paused, `.github/workflows/dependabot-policy.yml` closes each Dependabot PR that opens, reopens or is rebased,
with a comment, and `ci.yml`, `pr-evidence.yml`, `client-packages.yml` and `workflow-lint.yml` skip their jobs for
it. GitHub has no settings switch that stops version updates while the config file exists, so Dependabot keeps running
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

A Dependabot PR that changes `apps/mobile/package.json` still needs the simulator screenshot the PR Evidence check
asks for (AGENTS.md section 8) before it lands.

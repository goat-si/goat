# Dependabot

`.github/dependabot.yml` keeps the Rust (`/`), pnpm (`/`), Go (`/pen`, `/apps/mobile/modules/goat-pen/go`) and
GitHub Actions dependencies current on `goat2`. It runs once a week (Monday 09:00 KST), opens grouped PRs only (at most
2 open per ecosystem, 3 for npm) and waits 7 days after a release before proposing it. Dependabot PRs get the fast CI
subset like any other PR; full CI stays manual (`scripts/ci-full.sh`).

| Action | How | Commit? |
|---|---|---|
| Pause | `gh variable set DEPENDABOT_PAUSED -b true -R goat-si/goat` | no |
| Resume | `gh variable set DEPENDABOT_PAUSED -b false -R goat-si/goat` | no |
| Hard stop | `open-pull-requests-limit: 0` on every block of `.github/dependabot.yml` | yes |

While paused, `.github/workflows/dependabot-policy.yml` closes each Dependabot PR that opens, reopens or is rebased,
with a comment, and `ci.yml`, `pr-evidence.yml`, `client-packages.yml` and `workflow-lint.yml` skip their jobs for
it. Dependabot still runs its weekly update job; GitHub has no settings switch that stops version updates while the
config file exists. After resuming, the next weekly run opens fresh grouped PRs, or start one from Insights ->
Dependency graph -> Dependabot -> "Check for updates".

Not proposed by Dependabot, by design: major versions (owner-led migrations), the Expo SDK / React Native / React set
(one manual SDK bump; `react-native-*` patch releases still come in the `expo-and-react-native` group), the local
`file:` tarballs, and packages that `pnpm-workspace.yaml` forces with `overrides` or patches with
`patchedDependencies` (update those by hand with their patch). Lift an `ignore` entry in `.github/dependabot.yml`
to let one through.

A Dependabot PR that changes `apps/mobile/package.json` still needs the simulator screenshot the PR Evidence check
asks for (AGENTS.md section 8) before it lands.

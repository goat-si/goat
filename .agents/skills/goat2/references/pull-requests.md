# Pull requests

Rules: `AGENTS.md` "Landing and review (owner 2026-12-07)"; template: `.github/PULL_REQUEST_TEMPLATE.md`.

1. Fetch `origin/goat2` and branch from it in your own worktree. Keep changes focused; run the focused checks from
   [build and test](build-and-test.md) and record exact commands and results.
2. Review locally before the PR opens: Codex `gpt-6.1-terra` at xhigh, at most two rounds, only P0/P1 block. Risky
   code (store/log/fold, secrets, mesh/Pen/control, computer use, keyed MCP, process/sandbox, contracts) gets a full
   review; UI, tests, docs and fix-forward slices get a light check or none.
3. After committing, run `node scripts/check-discipline.ts origin/goat2 HEAD`; it checks added lines only. For a
   justified exception, put `// discipline-allow: <rule-id> <specific reason>` (or `#` for shell) on the same or
   preceding line.
4. Open one final PR against `goat2` and fill every applicable section of the template: Summary, exact Verification
   results with unrun checks, and Checklist. On an open PR there are no review rounds, no review-fix pushes and no
   `ci:*` labels; fast CI is the merge gate. Fixing a red check or a conflict is pushed to the same PR.
5. Never rebase or force-push a PR branch. On a conflict, merge `goat2` into the branch once, resolve and push.

## Screenshots and evidence

- UI changes: capture before/after screenshots with the `apps/web` Playwright e2e tools or GOAT screen tools. Do not
  commit them. After opening the PR run `scripts/pr-evidence-upload.sh <number> <before.png> <after.png>` (fork
  contributors add `--repo <owner/fork>`). Files are limited to 10 MiB each; the script pushes an asset-only
  `pr-assets` branch and replaces the PR's `## Screenshots` section with commit-pinned links. Videos are links;
  include an image too. Check assets for secrets before upload.
- Mobile production code under `apps/mobile/` (`src/**`, `modules/**`, `plugins/**`, `app.config.*`, `index.*`,
  assets, package and build config): boot `GOAT Dev iPhone` with the Hermes build of the PR head, confirm the app
  gets past the splash screen with no JS errors, and upload a real simulator screenshot with
  `scripts/pr-evidence-upload.sh <pr-number> <png>` after every push. The PR Evidence check fails with
  `missing_mobile_simulator_screenshot` until then; `ui-screenshot-waived` is only for zero-runtime-change PRs.
  The screenshot shows the changed screen populated, from a phone paired to an isolated seeded GOAT Dev host
  (`node scripts/mobile-paired-e2e.ts`, [test-goat-mobile](../../test-goat-mobile/SKILL.md)); a landing, splash or
  empty first screen does not count.
- Docs-only and skill-only PRs need no screenshots.

## CI slices

PRs run the fast Linux subset by default. Draft PRs run only `Repo Hygiene`, `Detect changed areas` and
`PR Fast Gate` until marked ready. Maintainer labels opt into slices: `ci:run` (fast checks on a draft),
`ci:rust-test`, `ci:rust-full`, `ci:web`, `ci:render`, `ci:mobile`, `ci:pen`, `ci:login`, `ci:mesh`, `ci:full`,
`ci:windows`. Ready PRs touching Pen or login paths run Pen critical or Login critical automatically. PR slices do
not certify a release: full CI is dispatched on an exact `goat2` SHA with `scripts/ci-full.sh <sha>`. Do not request
labels or merge without authorization.

## Credit

When carrying or reimplementing another author's work, add a literal
`Co-authored-by: <Name> <<id>+<login>@users.noreply.github.com>` trailer to the commit, the PR body and the final
squash message, then check the landed commit (`AGENTS.md` "Contributor commit attribution").

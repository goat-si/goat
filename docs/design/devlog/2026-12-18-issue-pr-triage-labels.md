# Issue and PR triage labels

## Goal

New issues and PRs on `goat-si/goat` get type, area, OS and (for issues) priority labels automatically, with the
same deterministic approach `lidge-jun/opencodex` uses, and every issue and PR open on 2026-12-18 is labeled once.

## Baseline & Audit Evidence

- Baseline `origin/goat2` f33db24edf (observed).
- opencodex source read on 2026-12-18 through `gh api` (observed). `pr-labeler.cjs` maps title prefixes to
  type labels with a commit fallback and a sticky human override. Its `issue-triage.yml` is a Copilot duplicate
  finder that comments and closes issues, which this port leaves out on purpose.
- `goat-si/goat` already had `area:<name>` labels (web, desktop, mobile, pen, ci, memory, server, goat-bot, remote,
  providers) and no type workflow (observed with `gh label list`).

## Decisions

- Kept the existing `area:<name>` spelling and used `os:<name>` to match it. The owner's brief wrote
  `area: mobile` with a space, but creating that would have made a second label next to each existing one.
  `priority: P0`..`P3` keep opencodex's spelling.
- `pr-labeler.yml` uses `pull_request_target` so fork PRs can be labeled, and checks out only the default
  branch's `.github/scripts`. All PR and issue text stays inside `actions/github-script`.
- PRs get no automatic priority. Issues get a priority hint only from strong evidence (see
  [the operations guide](../../operations/issue-pr-labels.md)).
- `ci.yml` is unchanged. A label added by a person restarts a PR's CI run, and the alternative (a separate
  concurrency group for unrelated labels) would post a second `PR Fast Gate` result on the same head commit.

## Commits

- 6cff40d2c2 fail-first tests (all three test files failed with `Cannot find module './triage-labels.cjs'`).
- cc4b9a997a classifier, workflows and backfill CLI.
- A follow-up commit on the same branch with the review fixes and these docs.

## Review

gpt-6.3-astra (high, default tier) reviewed f33db24edf..cc4b9a997a and reported P0=0 P1=0 P2=5 P3=3. Fixed before the
PR opened: the PR type is replaced only when the bot provably added it and an actorless event counts as a person's,
plans are recomputed from a fresh read just before writing, the new type is added before the old one is removed, a
422 on label creation is accepted only when the label then exists, backfill pagination never truncates silently and
`--number` reads items directly, the PR job dropped `issues: write`, truncated PR file or commit lists turn the
fallbacks off, and this guide now exists. The Dependabot exemption for the metadata-only labeler is written in
`pr-labeler.yml`.

## Backfill (2026-12-18)

`triage-backfill.cjs --apply` ran on every open item except #5939, then maintainer corrections were added where the
classifier abstained (types on `dev merge record`, ADEMark baseline and PR titles without a prefix, priorities on
issues without a declared severity). #5939 was labeled by hand because `crates/goat2-host-screen/` would have added
`area:cua` to a bot-mentions change. 21 labels were created and none edited or deleted. #6328, #6325 and #6332 were
merged while the backfill ran.

## Proofs

- `node --test .github/scripts/*.test.cjs`: 53 tests, 0 failures.
- `actionlint .github/workflows/*.yml`: clean.
- `node scripts/check-discipline.ts origin/goat2`: 0 findings.
- `node scripts/check-ratchets.ts`: exit 0.
- `git diff --check origin/goat2`: clean.

NOT RUN: a live run of `issue-triage.yml` or `pr-labeler.yml` (`pull_request_target` and `issues` runs load the
default branch, so they run only after this lands on `goat2`).
NOT RUN: a live check that `pull-requests: write` without `issues: write` is enough for every label call on a fork PR.

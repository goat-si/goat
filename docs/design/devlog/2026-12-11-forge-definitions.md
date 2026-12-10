# Forge definitions extraction (Forge Step 6 pre-clearance)

Base: `bba00f340e` (origin/goat2), merged with `e7efde8e56` once to resolve the generated `docs/v1-lift-inventory.md`.

## Problem

Forge Step 6 deletes the 10 `packages/v1/source-control-*` packages together with `apps/forge-helper`. Browser code still
reached those packages: `packages/v1/client-runtime/src/{sourceControlClients,changeRequestLinks,threadPullRequests,pullRequestLinkInput}.ts`
imported `@goat/source-control-core` and `@goat/source-control-definitions`, and web (`apps/web/src/v1`) and mobile read
every forge definition, icon, URL parser and autolinker through `@goat/client-runtime/source-control-clients`.

## Decisions

- Pure forge definitions, icons, URL parsing, autolinks, remote recognition and the registry live in
  `packages/goat2-client/src/forge-definitions/`, exported as `@goat2/client/forge-definitions`. They import only
  relative files (ratchet `goat2-client-impure-imports` 0/0); `url.ts` binds the platform WHATWG `URL` behind a structural
  type because the package builds without DOM types. `git.ts` holds pure copies of `canonicalRepositoryPath`,
  `parseGitRemoteRepository`, `normalizeGitRemoteUrl` (`packages/v1/shared/src/git.ts`) and `userlessScpRemoteHost`
  (`packages/v1/shared/src/sourceControl.ts`).
- `SourceControlDefinition<Kind>` and `SourceControlDefinitionRegistry<D>` are generic over the kind, so v1 keeps its
  type-only `SourceControlProviderKind` brand with no runtime change.
- The Effect `settings` schemas (`hostCredentialSettingsFields`, GitHub, GitCafe, Bitbucket settings,
  `readSourceControlHostSettings`) stay in the v1 packages, which become wrappers (pure definition + settings + v1 types)
  so `apps/forge-helper` builds unchanged. The v1 registry reuses the pure order constants.
- `makeThreadPullRequests` is browser-only and v1-typed, so it moved into `packages/v1/client-runtime/src/threadPullRequests.ts`.
- `readHostCredentialSettings` and the `HostCredentialSettings`/`HostAccountChoice` re-exports left
  `client-runtime`: no caller in the repository.
- Lift: adapted records in `scripts/v1-lift.d/forge_definitions.txt`; `scripts/v1-lift.d/forge_helper.txt` keeps the
  `pkg:` lines forge-helper still needs, and `scripts/v1-lift.py` emits their aliases into `apps/web/src/v1/aliases.json`
  (forge-helper builds its alias map from it). Those entries go away with forge-helper in Step 6.
- `@goat2/client` is a devDependency of `apps/forge-helper` (bundled into `dist/main.js`, never a runtime package).

## Review

One round, `gpt-6.1-terra` high, at `33f563ef0f`: PASS, no P0/P1. Fix-forward P2 (thin Cursor Origin test) done in
`f7d8e37a2e`. The lead's own bundle smoke found `@goat2/client` declared as a forge-helper runtime dependency
(`scripts/smoke-bundle.ts` assertion); moved to devDependencies.

## Verification (fresh, on the final head)

- `pnpm --filter @goat2/client test`: 132 files, 1343 tests passed (before the Cursor Origin additions; that file now 11/11).
- `pnpm --filter @goat2/client typecheck` and `pnpm -r typecheck`: exit 0.
- v1 suites: source-control-core 84, github 482, gitlab 316, bitbucket 114, forgejo 100, gitcafe 126, azure-devops 187,
  cursor-origin 9, client-runtime 5213 tests, all passed (`core` includes `forgeDefinitionsParity.test.ts`, comparing the
  pure git helpers and registry with v1).
- `apps/mobile/src/hermesRuntimeSafety.test.ts`: 4 passed (the `gitHubMedia.ts URL.parse` allowance is gone; the pure
  module parses with try/catch).
- `@goat2/forge-helper`: typecheck exit 0, tests 238 + 325 passed, `build` ok, `smoke`: "bundle smoke: OK".
- `pnpm check:ratchets` exit 0 (`goat2-client-impure-imports` 0 / 0); `pnpm check:parity` 0 findings;
  `python3 scripts/v1-lift.py --check` 0 problems; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- `rg '@goat/source-control' apps/web/src apps/mobile packages/v1/client-runtime`: no source import left.

NOT RUN: mobile simulator proof (no production file under `apps/mobile/` changed; only the Hermes guard test).
NOT RUN: full CI suite (`scripts/ci-full.sh`), batch-only by policy.

## CI round on the PR (after #5110 and #5111 landed)

- Merged origin/goat2 (`97315b2ae3`) once more; `python3 scripts/v1-lift.py --check` still reported 0 problems.
- Repo Hygiene failed in `scripts/test-v1-lift.sh`, not in the check: its drift fixture was
  `packages/v1/source-control-github/src/shared/icon.ts`, which this change turned into an adapted wrapper, so the harness got
  "adapted file differs from recorded SHA-256" where it expects "lifted file differs from v1". The fixture is now the verbatim
  `packages/v1/contracts/src/sourceControl.ts`, which outlives Step 6. `bash scripts/test-v1-lift.sh` reproduced the failure
  before the fix and prints "test-v1-lift: ok" after it.
- `apps/web/src/v1/seam/components/pullRequest/LinkPullRequestDialog.tsx` changed one import (registry from
  `@goat2/client/forge-definitions`), so the PR carries UI evidence: the web prototype (`pnpm --filter @goat2/web dev`) with
  the Link pull request dialog reading a pasted GitLab merge request URL as `gitlab.com/gitlab-org/gitlab #123456`
  (`scripts/pr-evidence-upload.sh`).
- Re-run on the merged head: `pnpm -r typecheck` 0, `pnpm check:ratchets` 0 (`goat2-client-impure-imports` 0 / 0),
  `pnpm check:parity` 0 findings, `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

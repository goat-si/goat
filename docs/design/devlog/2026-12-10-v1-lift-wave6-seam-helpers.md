# v1-lift wave 6: PR link anchors, search URL templates and background work holds off packages/v1 (2026-12-10)

Part 3 `v1-lift`, after wave 3 (#4990), wave 4 (#4992) and wave 5 (#4997). Base `origin/goat2` @ `90f815bf78`
(wave 4 and wave 5 had landed by then; the work started on `f521c5a696` and was rebased before the PR opened).

## Audit of the remaining seam imports

Observed with `git grep` over non-test files in `apps/web/src/v1/seam/goat2/`: at the base they import 33 distinct
packages/v1 modules through `@goat/shared/*` or relative `packages/v1/*` paths; after this change 31.
`@goat/shared/preview` stays because `resolveAddressBarInput` still comes from it. The parity tests add
`@goat/shared/{pullRequestAnchor,preview,orchestrationV2PendingBackgroundWork}` on purpose.

Excluded from this wave: the domains moved by waves 4 and 5 and every file they edited; the two split folders pinned in
`scripts/v1-lift.d` (`palette/command-palette`, `timeline/messages-timeline`): a first pass also moved
`resolvePastedPath` (`@goat/shared/path`) out of `palette/command-palette/usePaletteViewNavigation.tsx`, and
`python3 scripts/v1-lift.py --check` refused it because that folder's SHA-256 is pinned, so it was reverted; keybindings
and theme palettes (Schema-backed settings shared with many lifted files); `contracts/src/server.ts` (contract types);
and the composer context records (wire formats).

## What

Three pure domains, function bodies unchanged:

- PR link anchors. `forge/V1PullRequestCode.tsx` and `forge/V1PullRequestDetailSurface.tsx` now import
  `forge/pullRequestAnchor.ts`: GOAT 1's `parsePullRequestAnchor` and `pullRequestLinkCommit` with their private
  helpers and the anchor types. The path digest and review anchor helpers, which need hashing or comment lists and are
  not called by the seam, stay in the GOAT 1 module.
- Search URL templates. `browser/V1BrowserTab.tsx` and `generalSettingsBridge.tsx` now import
  `browser/searchUrlTemplate.ts`: GOAT 1's `isValidSearchUrlTemplate` and `resolveSearchUrlTemplate` with the engine
  template table. The engine union is declared locally. `resolveAddressBarInput` stays on GOAT 1 because it throws
  `PreviewUrlNormalizationError`, a Schema tagged error that the lifted address error toast recognizes by type.
- Background work holds. `composer/threadComposerBanners.ts` now imports `composer/backgroundWorkHold.ts`: GOAT 1's
  `backgroundWorkHoldsCompletion` and its private kind rule. Only the parameter types changed: a local
  `BackgroundWorkHoldInput` with the same `kind` and `awaited` fields as `OrchestrationV2PendingBackgroundTask`.

Lifted v1 files keep the v1 modules through `apps/web/src/v1/aliases.json`. None of the five importers is pinned in
`scripts/v1-lift.d`, and no entry is added for the helpers (same as earlier waves).

## Provenance

`docs/PROVENANCE.md` is left unchanged in this PR so it cannot conflict with other open v1-lift PRs. The rows to add
there later:

| GOAT 2 file | Source (in this repo, @ `90f815bf78`) | Note |
|---|---|---|
| `apps/web/src/v1/seam/goat2/forge/pullRequestAnchor.ts` (used by `forge/V1PullRequestCode.tsx`, `forge/V1PullRequestDetailSurface.tsx`) | `packages/v1/shared/src/pullRequestAnchor.ts:5-115,157-164` | Copied without changing the rules. Only `parsePullRequestAnchor` and `pullRequestLinkCommit` are exported; `pullRequestAnchorMatchesUrl`, `resolvePullRequestReviewAnchor` and `pullRequestDiffPathMatches` (`:117-155`) are left out. A parity test compares both modules. |
| `apps/web/src/v1/seam/goat2/browser/searchUrlTemplate.ts` (used by `browser/V1BrowserTab.tsx`, `generalSettingsBridge.tsx`) | `packages/v1/shared/src/preview.ts:127-174`, engine literals from `packages/v1/contracts/src/settings.ts:210-219` | Copied without changing the rules. `resolveAddressBarInput` and its errors stay in the GOAT 1 module. A parity test compares both modules, alone and through `resolveAddressBarInput`; a type test keeps the engine union equal to the settings schema's. |
| `apps/web/src/v1/seam/goat2/composer/backgroundWorkHold.ts` (used by `composer/threadComposerBanners.ts`) | `packages/v1/shared/src/orchestrationV2PendingBackgroundWork.ts:94-113`, task fields from `packages/v1/contracts/src/orchestrationV2.ts:893-929` | Copied without changing the rule; the parameter type is declared locally. A parity test compares both modules; type tests keep `kind` and `awaited` equal to `OrchestrationV2PendingBackgroundTask`. |

## Tests

- `forge/pullRequestAnchor.test.ts` (29 tests): GOAT 1's cases for both functions, null/empty input, digest
  lowercasing, Forgejo `/pulls/` paths, tab names in any case, and a sweep of 6 bases x 19 paths x 32 hashes plus 7 odd
  inputs (3,655 URLs) through both functions against the GOAT 1 module, plus a type test on the anchor shape.
- `browser/searchUrlTemplate.test.ts` (7 tests): GOAT 1's cases, every engine's template, accepted and refused custom
  templates, and a sweep of every settings schema engine x 25 custom templates against the GOAT 1 module, each also
  fed through GOAT 1's `resolveAddressBarInput` with 6 inputs; a type test keeps the local engine union equal to the
  settings schema's.
- `composer/backgroundWorkHold.test.ts` (8 tests): GOAT 1's cases, every kind with and without `awaited`, mixed and
  empty lists, and every list of up to three tasks from 10 shapes (including two kinds outside the union, 1,111 lists)
  against the GOAT 1 module, plus type tests on the task fields.

`pnpm -r typecheck` does not compile seam test files, so the type tests were checked with a temporary tsconfig extending
`apps/web/tsconfig.v1.json` over the three test files (exit 0, file removed afterwards); with an extra kind planted in
the local union, the same run failed with TS2345. Mutation checks (line `start < 1` -> `start < 0`, authority check
removed, `previous.length + 1` -> `+ 2` in the reverted pasted path copy, `background_task` -> no hold) each made
1-4 tests fail; the copies were restored.

## Verification

Code head `bd4b503df4` on base `90f815bf78`, macOS. The final commit only fills this section; `v1-lift --check` and
`check-discipline` were rerun on the final head with the same results.

- Vitest (`apps/web`, unit + unit-compiled) over the three new test files, `src/v1/seam/goat2/composer/`, `forge/`,
  `browser/`, `generalSettings.test.tsx` and `src/settings/general`: 104 files, 820 tests passed (the new files: 29, 7
  and 8 tests). Browser project `browser/V1BrowserTab.browser.test.tsx`, `forge/Code.browser.test.tsx`,
  `forge/CodeParity.browser.test.tsx`: 35 tests passed.
- `pnpm -r typecheck`, `pnpm check:i18n` (0 problems), `pnpm check:ratchets` (react-compiler-bailouts 0/0): exit 0.
  `scripts/ratchets.json` is unchanged.
- `python3 scripts/v1-lift.py --check`: 1571 lifted, 228 bridges, 68 externals, 0 problems.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- A-Gate (Codex gpt-6.1-terra, xhigh) on `bd4b503df4`: PASS, no P0/P1. It byte-compared the three copies with their
  sources (identical bodies; only the background work parameter types differ), checked the provenance line ranges and
  schema literals, and found no overlap with #4992/#4997 or the lift manifest.
- C-Gate (Codex gpt-6.1-terra, xhigh) on `bd4b503df4`: PASS, no P0/P1. It reran the targeted Vitest (44 tests) and
  importer suites, v1-lift and discipline checks, confirmed the test counts and sweep sizes, and reran the type tests
  with its own temporary tsconfig (exit 0).
- Both gates raised one P3: this section was a placeholder. Fixed in the final commit.
- C-Gate P2, fix forward: no repository typecheck compiles seam test files (`apps/web/tsconfig.json` excludes
  `src/v1`; `apps/web/tsconfig.v1.json` lists entry files), so the `expectTypeOf` checks in this wave and in earlier
  waves run only when someone compiles them by hand. Adding seam tests to a typecheck gate means changing an
  `apps/web` tsconfig, outside this lane's paths; left for a follow-up.

NOT RUN: full web Vitest suite, Playwright/e2e, cross-platform full CI (pure helper move; fast CI covers the PR),
continuous typecheck of the new type tests (see the P2 above).

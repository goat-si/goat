# Cut 2C: phone imports of packages/v1/shared moved to @goat2/client (2026-12-11)

Lane Cut 2C, base `origin/goat2` `bba00f340e` (Cut 2A precedent: [2026-12-10-overnight-cut2a-v1-seam-reduction.md](./2026-12-10-overnight-cut2a-v1-seam-reduction.md)).

## Goal and limits

Move pure `packages/v1/shared` modules that `apps/mobile` and `apps/desktop` import into `@goat2/client`, repoint those apps,
and delete shared modules nothing imports. `apps/web/src/v1/seam/**` and `scripts/ratchets.json` belong to Cut 2B (lane
cc-03) and were not touched; `apps/web` keeps its `@goat/shared` imports through the v1 re-exports.

## Audit

- `apps/desktop` has no `@goat/shared` import (two comments in `apps/desktop/src/preview/` only), so nothing changes there.
- `apps/mobile` had 388 `@goat/shared/` lines in 272 files. A scratch closure audit (not committed) marked a module movable
  when it and everything it imports use only relative files: no Effect, `@goat/contracts`, remark or Node.
- Deferred: `chartJson` (1,805 lines, over the 1,000-line ceiling), `gitPatchPath` (TextEncoder/TextDecoder, a Hermes
  question), `releaseResource`/`cliRelease` (release logic with one phone use). The large phone imports
  (`composerContextReferences`, `usageLimits`, `git`, `model`, `threadLinks`, `themePalettes`) depend on
  `@goat/contracts` or Effect and need GOAT 2 replacements, not moves.
- Dead: 15 shared modules have no importer anywhere in the workspace (exact specifier and relative-import search, the
  package's own `@goat/shared/*` self-imports included; `symlink` looked dead but `atomicWrite.ts` imports it, so it stays).

## Change

- 23 modules `git mv`-ed to `packages/goat2-client/src/shared/`, each behind a subpath export in one block of
  `packages/goat2-client/package.json`: `goat-connect`, `mobile-app-identity`, `mobile-pairing-link`,
  `delimited-preview`, `brand-channels`, `diff-cut-lines`, `image-dimensions`, `project-favicon`,
  `speech-recommendation`, `string`, `text-direction`, `third-party-licenses`, `chat-list`, `favicon`,
  `host-classification` (favicon's dependency), `goat-mark`, `markdown-frontmatter`, `motion-tokens`,
  `proposed-plan-text`, `relay-url`, `search-ranking`, `standing-instructions`, `thread-search`.
- Each `packages/v1/shared/src` file left behind is `export * from "@goat2/client/<subpath>"`, pinned with an
  `adapted:` line in the new `scripts/v1-lift.d/cut2c_client.txt` (goatConnect's pin moved there from
  `design_system.txt`); `docs/v1-lift-inventory.md` regenerated.
- Exports only v1 code or tests use stay in the v1 file next to the re-export, as in Cut 2A, so
  `ts-orphan-exports-and-stubs` does not grow: `buildMobilePairingLink`, `readPairingAppLink` (the phone only reads
  `MOBILE_PAIRING_URL_PARAM`, so `parseUrl` stays in v1), `GOAT_MARK_GRID`, `goatMarkSvgElements`,
  `formatHostForUrl`, `GOAT_CONNECT_CLI_COMING_SOON_MESSAGE`, `isProjectFaviconPath`, `isSecureRelayUrl`. Their tests
  (`mobilePairingLink`, `projectFavicon`, `relayUrl`) stay in `packages/v1/shared`; the other 14 tests moved with
  their modules (`vitest` instead of `vite-plus/test` / `@effect/vitest`).
- Code changes beyond the move: per-file `declare const URL` like Cut 2A (no DOM lib in the client), and the 33
  non-null assertions the client's `non-null-assertions` budget counts rewritten without `!` (`hostClassification`
  reads address parts through `at()`, `imageDimensions` bytes with `?? 0`, two required regex groups with `?? ""`);
  every read is behind a length check, so behavior is unchanged.
- `apps/mobile` imports, `vi.mock` specifiers and README text repointed to the 23 new subpaths and to the 11 Cut 2A
  subpaths (`claude-compaction`, `codex-artifact-templates`, `composer-trigger`, `file-links`, `file-preview`,
  `image-mime`, `markdown-links`, `media-preview`, `path`, `video-mime`, `viz-chart-runtime`).
- Deleted (0 importers): `analyticsAllowlist`, `boundedProcessOutput`, `closedPipe`, `codexAuthCallback`,
  `databaseMigrationLog`, `desktopAppServer`, `devProxy`, `editor`, `httpReadiness`, `markdownImages`,
  `markdownTextLines`, `officeCjkFontAssets`, `testing/fileNames`, `threadTranscript`, `windowsHostProcess`, and their
  `package.json` exports. `docs/PROVENANCE.md` no longer calls the forge helper copy byte-identical to the deleted file.

## Numbers

| Measure | Before | After |
|---|---|---|
| `@goat/shared/` lines in `apps/mobile` | 388 | 229 |
| `apps/mobile` files importing `@goat/shared` | 272 | 182 |
| `packages/v1/shared/src` modules | | -15 deleted |
| `goat2-client-impure-imports` | 0 | 0 |
| `ts-orphan-exports-and-stubs` (ceiling 300) | | 298 |
| `@goat2/client` tests | 119 files, 1,222 | 133 files, 1,308 |

## Verification (DESKTOP-7ITA50E, Windows 11, Node 26.12.1 on PATH)

- `pnpm --filter @goat2/client test` and `typecheck`, `pnpm --filter @goat/shared typecheck`,
  `pnpm --filter @goat/mobile typecheck`, `pnpm -r typecheck`: pass.
- `packages/v1/shared` tests for the kept extras and importers (`mobilePairingLink`, `relayUrl`, `projectFavicon`,
  `goatBotNames`, `htmlRender`, `path`): 6 files, 108 tests pass.
- `pnpm --filter @goat/mobile test`: 895 of 901 files pass. The 6 failures: `pairing.test.ts` (fixed: it imports
  `buildMobilePairingLink` from v1 again, and passes) and 5 files that fail the same way on the untouched base on this
  Windows machine (`AddProjectScreen`, `i18n/catalogs`, `AppSymbol`, `checkout-new-task-branch`,
  `hermesRuntimeSafety`: backslash paths and git worktree fixtures; 8 failing tests on base).
- `node scripts/check-ratchets.ts`, `pnpm check:parity` (0 findings), `pnpm check:i18n` (0 problems),
  `scripts/v1-lift.py --check` (0 problems; run through a scratch wrapper that sets `os.path = posixpath`, because the
  script builds `git cat-file` paths with `os.path` and fails on Windows before reaching this change).

NOT RUN: `hermesRuntimeSafety.test.ts` cannot run on Windows (its module walk compares `/` paths), so the Hermes API scan of
the moved modules runs only on macOS/Linux CI; the moved code is unchanged apart from the `!` rewrites and was already
in the phone bundle through `@goat/shared`.

## Merge with goat2 4809ad261f

`origin/goat2` moved 7 commits (#5109-#5115) while the PR was open; merged once (no rebase). Conflicts:
`apps/mobile/src/features/files/filePath.ts` and `apps/mobile/src/lib/markdownMedia.ts` (goat2's new imports kept, the
moved modules on their client subpaths), `packages/goat2-client/package.json` (goat2's `./motion` export kept after the
Cut 2C block), `docs/v1-lift-inventory.md` (regenerated). After the merge `pnpm -r typecheck`, the client tests,
`check-ratchets` (298/300, 0/0, 0/0), `check:parity`, `check-discipline` and `v1-lift.py --check` pass again.
`src/lib/markdownMedia.test.ts` (from #5115) fails 5 cases on this Windows machine on untouched `origin/goat2` too.

## Repo Hygiene fix and merge with goat2 95af614366 (#5121)

Repo Hygiene runs `node --test scripts/mobile-paired-e2e.test.ts` with bare Node and no `node_modules`. The script
imported `packages/v1/shared/src/mobileAppIdentity.ts` by path, which now re-exports `@goat2/client`, so it threw
`ERR_MODULE_NOT_FOUND: Cannot find package '@goat2/client'`. `apps/mobile/app.config.ts` had the same exposure: Expo
loads it with `require()`, which cannot resolve `@goat2/client`'s import-only export condition. The four path imports
(`scripts/mobile-paired-e2e.ts`, `scripts/mobile-testflight.ts` and its test, `apps/mobile/app.config.ts`) now point at
`packages/goat2-client/src/shared/<module>.ts`, whose files import only relative paths.

Proof: a `git archive` of `scripts` and `packages/goat2-client` into a folder with no `node_modules` runs
`node --test scripts/mobile-paired-e2e.test.ts` (24 tests; the same 3 Windows-only failures as untouched
`origin/goat2`: symlink, SIGTERM and path tests), where the previous head fails with `ERR_MODULE_NOT_FOUND`.
`pnpm exec expo config --type public` loads the config (GOAT 2, scheme goat2, `si.goat.goat2.mobile`). A static
import-closure scan of the Repo Hygiene node suites finds no bare specifier besides `node:`.

`origin/goat2` then moved 5 commits (#5121 deleted 13 v1 packages); the merge conflicted only in
`docs/v1-lift-inventory.md` (regenerated, `v1-lift.py --check` 0 problems). `check-ratchets` passes
(`ts-orphan-exports-and-stubs` 302/302 under the ceiling #5121 set, 0/0 impure imports, 0/0 non-null).

## Merge with goat2 4198e75c17 (v1 teardown queue: #5160, #5116, #5165, #5119, #5136, #5149)

47 commits; merged once, no rebase or force push. Resolutions:

- `searchRanking` was the only module both lanes moved: Cut 2B (#5116) moved it to the same `@goat2/client/search-ranking`
  subpath. goat2's client file, test and v1 stub are kept (byte-identical test), and Cut 2C's duplicate pin is dropped from
  `cut2c_client.txt` (`cut2b_client.txt` pins the stub). Cut 2C now moves 22 modules.
- `packages/goat2-client/package.json`: both export blocks kept (138 exports, no duplicate key, every path exists).
  `packages/v1/shared/package.json`: goat2's list minus Cut 2C's 15 deleted modules (the diff against goat2 is exactly those
  15 entries).
- Six mobile files (`goatBotComposerTriggers`, `pullRequestDiffPages`, `terminalMenu`, `AssistantMarkdownContent`,
  `ComposerCommandPopover`, `threadActivity`): each side had repointed a different import to `@goat2/client`; the
  resolution keeps every import on its client subpath and goat2's `useMemo` import.
- goat2's new `SettingsHubNodesRouteScreen.idle.test.tsx` mocked `@goat/shared/goatConnect`, which the screen no longer
  imports, so the mock would have stopped applying; it now mocks `@goat2/client/goat-connect`.
- Cut 3E (#5160) removed the last caller of `listensOnLoopback`, which made it a new orphan (273/272). It and
  `isWildcardHost` (used only by it) had no caller anywhere, v1 included, so both are deleted from the client's
  `hostClassification.ts`.
- `docs/v1-lift-inventory.md` regenerated.

Verification on the merged tree (`pnpm install --frozen-lockfile` first: the merged lockfile adds `@goat2/client` to
`packages/v1/source-control-core`, and without it typecheck failed with TS2307 on `@goat2/client/forge-definitions`):
`pnpm -r --workspace-concurrency=1 typecheck` exit 0; `pnpm check:ratchets` exit 0 (`ts-orphan-exports-and-stubs` 272/272,
0/0, 0/0); `scripts/v1-lift.py --check` 0 problems both through the Windows wrapper and unmodified under WSL `python3`
(`GIT_DIR` pointed at the worktree's git dir); `@goat2/client` tests 192 files, 1,898 tests pass; the touched mobile set
1,611 of 1,612 tests pass. `src/lib/threadActivity.test.ts` "promotes completed image_gen.imagegen output images" fails the
same way on untouched `origin/goat2` 4198e75c17. The Repo Hygiene node suites load with no `ERR_MODULE_NOT_FOUND` (26 of 30
pass; the 4 failures are the Windows-only cases that fail on untouched `origin/goat2`).


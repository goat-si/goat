# vite-plus 1.4.0 to 1.11.1 (security)

## Goal
`pnpm audit` no longer reports `vite-plus`. The bump moves only the `vite-plus` toolchain, and the suites that run on
it (`packages/contracts`, `packages/shared`, `packages/pen-protocol`) stay green. Dependabot ignores the package
because `packageExtensions` pins it for `@effect/vitest`.

## Baseline & Audit Evidence
Base `origin/goat2` `ad85f5ca06` (2026-12-24).
- `pnpm audit` on the base: 1 critical, 2 high, 1 low. Three are `vite-plus` 1.4.0: GHSA-p4f5-76q4-ffq7 (critical,
  `<1.5.1`), GHSA-p79r-mf8q-r78h and GHSA-5qr3-w62x-jmwx (high, `<=1.5.0`). The low one is `katex` 0.16.47
  (GHSA-238p-pmpm-9mq7), outside this change.
- Version pins: `packages/{contracts,shared,pen-protocol}/package.json`, the `pnpm-workspace.yaml` catalog entry and
  `packageExtensions["@effect/vitest@*"]`. No `apps/*` manifest names `vite-plus`.
- Uses: `vp test run` in those three packages, `vite-plus/test` imports in their tests and in the `@effect/vitest`
  patch, and a type-only `Plugin` import in `scripts/lib/third-party-licenses.ts`. Four
  `crates/goat2-parity/v1-runner/*.test.ts` files import `vite-plus/test` too, but run inside a GOAT 1 checkout with
  its own version. `oxlint` names it as an optional peer. The Rust host's `.vite-plus` paths describe a user's global
  Vite+ install and do not depend on this version.
- `packages/vite.packages.config.ts` aliases `vite-plus/test` to `node_modules/vite-plus/dist/test/index.js` and skips
  the alias without a word when that file is missing. The file is the same one line in the 1.4.0 and 1.11.1 tarballs.
- Base suites on Node 26.12.1: contracts 152 files / 1116 tests, shared 120 / 1789, pen-protocol 18 / 466, all passed.

## Decisions
- Target 1.11.1 (2026-12-18). 1.5.1 clears the audit, but 1.11.1 also fixes four high advisories that the npm audit
  data does not list yet (GHSA-9hp4-wvx6-pwcw, GHSA-ff83-cvp9-h5h3, GHSA-h9gv-f842-2hfx, GHSA-w3fr-4c3g-xhw3) and
  updates five bundled dependencies with advisories. It pins vitest 5.1.2 and oxlint 1.98.0 exactly and bundles
  rolldown 1.5.1, the versions this repo already uses.
- 1.12.0 is npm `latest`, published 2026-12-24 02:06 UTC. pnpm 12's one-day release age accepts it only by writing ten
  `minimumReleaseAgeExclude` entries, and it brings a second oxlint (1.99.0). It fixes one more high advisory,
  GHSA-wjh6-3hx9-jchm, in the package-manager download of `vp`. The pinned copy here only runs `vp test run`, which
  downloads none. A developer's global `vp` (`scripts/lib/node-runtime.ts` suggests `vp env exec`, the Rust host runs
  `vp install -g`) is a separate install and needs its own upgrade to 1.12.0.
- Release notes 1.5.0 to 1.11.1, breaking or behaviour changes: cached `vp run` tasks get fewer variables (1.9.0), `vp
  pack` drops `@typescript/native-preview` (1.9.0), plugins no longer change `check`/`pack`/`run`/`staged` settings
  (1.10.0), type-aware lint moves from oxlint-tsgolint to tsrs (1.7.0), newer oxlint and oxfmt rules. The repo uses
  none of these commands. What reaches it is vitest 5.0.5 to 5.1.2 in the three suites, the version `apps/web` already
  runs.
- New in the tree: `tsrs` 7.1.0-rc.5 (Apache-2.0, a release candidate that vite-plus pins exactly) replaces
  `oxlint-tsgolint`, and `yuku` 0.30.1 (MIT) replaces `yuku-core` and `yuku-parser` 0.19.0. Neither has an install script,
  and `vp test run` loads neither.
- The Dependabot ignore stays: Dependabot cannot move the `packageExtensions` pin with the others.

## Plan (class C3: a shared dev toolchain and the lockfile)
1. Red first: `packages/shared/src/testing/vitePlusPin.test.ts` checks that the five pins and the lockfile name one
   version, that it is at least 1.11.1, and that the aliased runner file exists. It fails on 1.4.0. The `client
   packages` workflow runs it on changes to the lockfile, the workspace file and the three packages.
2. Set the five pins to 1.11.1 and run `pnpm install`. Accept the lockfile only if every changed package version
   belongs to the `vite-plus` dependency tree and no other importer changes a version, peer suffixes aside. In ten
   importers `vitest` stays 5.1.2 and gains the peer `@vitest/browser-preview`, and `oxlint` stays 1.98.0 with the new
   `vite-plus` peer.
3. Update the version in `docs/structure/40_deps.md` and point the Dependabot ignore comment at the test. Records of
   past work (`docs/PROVENANCE.md`, `docs/lanes/PART9.md`, older devlogs) keep 1.4.0.
4. Check: `pnpm install --frozen-lockfile`, `pnpm audit`, `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm
   check:ratchets`, `pnpm check:i18n`, `pnpm check:parity`, `node scripts/check-discipline.ts origin/goat2 HEAD`, the
   web production build, `node apps/web/scripts/check-entry-bundle.mjs`, the three client package suites, the
   `apps/web` unit and browser suites, and the `packages/goat2-client`, `apps/desktop` and oxlint plugin suites. A
   failure is compared with the same command on the base.
5. Independent code review with 0 P0 / 0 P1, then a verified git bundle, its SHA256 and the PR body.

Way back: revert the commit and run `pnpm install --frozen-lockfile`. Nothing shipped or stored depends on the
version.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/7611a43d` | vite-plus security lane | pins, lockfile, pin test, docs | see PR |

## Verification Proofs
Linux x64, Node 26.12.1, pnpm 12.14.0, after deleting every `node_modules` and running `pnpm install --frozen-lockfile`.
- Red first: on 1.4.0 the pin test failed with `vite-plus 1.4.0: expected false to be true`. It passes on 1.11.1.
- `pnpm audit`: 1 critical, 2 high, 1 low before. 1 low (`katex`) after.
- Lockfile: 84 package versions removed, 49 added, all in the `vite-plus` tree. No package that `apps/web` already used
  changed version, and the package set of `apps/desktop` is identical.
- Exit 0: `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets` (no limit changed), `pnpm check:i18n`,
  `pnpm check:parity`, `node scripts/check-discipline.ts origin/goat2 HEAD`, `pnpm --filter @goat2/web build`,
  `node apps/web/scripts/check-entry-bundle.mjs`. The web build has the same file names, content hashes and sizes as the base.
- Suites on vitest 5.1.2: contracts 1116, shared 1793 (4 new), pen-protocol 466, `packages/goat2-client` 4127, oxlint plugin
  228, all passed.
- `apps/desktop`: 2617 passed, 3 failed. The base fails the same 3, all in "prepared compile cache on Node itself".
- `apps/web` unit, two full runs: 11511 of 11512 passed, then 11505 with 2 timeouts and one worker that did not start.
  The base passed 11512. The failing files differ between runs and passed 5 of 5 reruns on both lockfiles.
- `apps/web` browser, two full runs: 1 and 6 of 1478 failed, on a machine with load 7 to 13 on 4 cores. The base run
  failed 1. Rerunning the affected files 5 times on each lockfile gave intermittent failures on both (3 of 5 runs each),
  in the same `NativeHistory` and `ThreadModeAgents` tests.
- Independent plan audit and code review (Opus 5.6, high): 0 P0, 0 P1 each. Their P2 and P3 items are taken.
- NOT RUN: macOS and Windows installs, CI on a pull request, and a fully green `apps/web` unit or browser run on this commit.

## Open Gaps
1. GHSA-wjh6-3hx9-jchm is fixed in 1.12.0. Move there in the next toolchain bump, together with oxlint 1.99.0.

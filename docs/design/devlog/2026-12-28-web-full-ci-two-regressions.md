# Two web failures in the full CI run on e690fe0976

## Goal
The web unit and browser suites pass in the full CI run again, without loosening what the two failing tests check.

## Baseline & Audit Evidence
- Reported: CI run 52400616179 (`lane=full`) on `e690fe097677` failed one test in "Web & Desktop" and one in "Web browser".
- Observed on `0b50a9fcb8` (`goat2`, 2026-12-28), which every line number here refers to:
  1. `apps/web/src/threads/threadStateParityTimeline.test.tsx:391` ("Fix 4") fails on every run. It expected a settled, unfinished
     `todo_list` of Codex to be hidden. `8f8735c07e` (#7693) made that banner persist for every provider on purpose
     (`apps/web/src/composer/threadComposerBanners.ts:103`) and updated
     `threadComposerBanners.test.ts` and `threadStateSeamParity.test.ts`, but not this test. #7719 changed no web file.
  2. `apps/web/src/office-pack/officePack.browser.test.tsx:70` ("does not download the viewer for a file that is not a document")
     passes alone and fails when another file opened a document earlier in the same browser context. The ten names CI found are
     exactly the ten files of the `office` pack, with no `.part` file. Vitest makes one Chromium context per parallel session
     and runs many test files in it, so the origin's private file storage carries over. Which files share a session depends on
     timing, hence the failure came and went.
  3. With `--no-file-parallelism`, two tests of `apps/web/src/office/HangulFilePreview.browser.test.tsx` (lines 153 and 167) fail for
     the same reason.

## Decisions
- Banner (this lane): keep the behaviour of #7693 and correct the outdated expectation. The test now also proves that a newer
  Codex session hides the banner.
- Storage (this lane): empty the private file storage in `apps/web/src/test/isolateBrowserStorage.ts`, the setup file that already
  gives each browser test file its own `localStorage`. The assertions of the office tests are unchanged. A worker that was ended
  while it wrote can keep its file locked for a moment, so the setup tries again for up to 15 seconds and then fails.
- No product code changed.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/web-full-ci-two-regressions` | web full CI fix lane | web tests and test setup | reviewed at `79fa911399`, based on `0b50a9fcb8` (2026-12-28) |

## Verification Proofs
Observed on this branch on Linux, with the Chromium build that the pinned Playwright 1.66.0 installs (all from `apps/web`):

- Before, on `0b50a9fcb8`: `vitest run --project unit src/threads/threadStateParityTimeline.test.tsx` -> 1 failed.
  `vitest run --project browser --no-file-parallelism` with `OfficeFilePreview`, `HangulFilePreview` and `officePack` -> 3 failed,
  18 passed. The new `src/test/isolateBrowserStorage.browser.test.ts` with the old setup file -> 1 failed.
- After: the four unit files on this banner -> 30 passed. `src/office/`, `src/office-pack/` and the storage test in one session, one
  file after another -> 23 passed, in 6 of 6 runs. `src/office-pack/` alone -> 7 passed, in 5 of 5 runs. The storage test in its
  final form -> passed in 10 of 10 runs.
- Full browser project -> 1814 passed, 18 failed. The 18 are WebGL tests in five files (`src/device/`, `src/terminal/ghostty/`): the
  machine cannot create a WebGL context. The same 18 fail there with the original setup file.
- `pnpm --filter @goat2/web typecheck` -> exit 0. `pnpm lint:oxlint` on the changed folders -> exit 0.
- Independent review of `79fa911399` (Codex, `anthropic/claude-opus-5-6`, high): approved, no P0, P1 or P2. After it only a
  comment, a test title and this entry changed.

- Full web unit projects (`pnpm test`) on Node 22.24.0 -> 13575 passed, 3 skipped, 10 failed in four files this branch does not
  touch. Those four files and the banner test on the pinned Node 26.12.1 -> 36 passed. The office and storage tests in one
  session on Node 26.12.1 -> 23 passed.

NOT RUN: the 18 WebGL tests on a machine with WebGL, the full unit and browser projects on Node 26.12.1, the `browser-perf`
project (it uses the same setup file), macOS and Windows.

## Open Gaps
- P3: IndexedDB still carries over between browser test files in one session. Tests that need it empty clear it themselves
  (for example `apps/web/src/artifacts/offline/offlineStore.browser.test.ts:14`). No failure is known. Next step: empty it in the same setup file if one appears.

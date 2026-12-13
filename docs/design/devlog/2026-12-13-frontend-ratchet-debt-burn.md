# Quiet-window frontend ratchet debt burn (2026-12-13)

Part 1-02 / Part 5-02 hygiene in `packages/client-runtime` and `apps/web/src/components`. Base `origin/goat2`
`441baf2c35`, merged forward to `82fa011ed0`. No behavior change, no edit under `crates/goat2-host-core/src` or
`apps/mobile`. Merge freeze: the PR stays Ready and unmerged.

## Measured before

| Ratchet | Current / ceiling | In scope |
|---|---|---|
| `ts-orphan-exports-and-stubs` | 226 / 226 | 15 (14 components, 1 client-runtime) |
| `deep-relative-package` | 16 / 16 | 3 |
| `v1-seam-pkg-v1-imports` | 100 / 101 | 17 component seam files |
| `file-lines-over-1000` | 0 / 0 | 0 |

## Change

- Four component files imported one-line client-runtime re-exports. `ChatMarkdownMedia.tsx`,
  `markdownImageGallery.ts` and `media/MediaActions.ts` reached `packages/client-runtime/src/mediaReference.ts` by a
  relative path; `LinkPullRequestDialog.tsx` imported `@goat2/client-runtime/pull-request-link-input`. Both shims are
  `export * from "@goat2/client/runtime/..."`, so the files now import those `@goat2/client/runtime` modules directly
  (precedent: `apps/web/src/lib/providerSkills.ts`). Same module, same code.
- Seven component exports had no reference anywhere, tests included, and are deleted: `expandedImageKey`,
  `hasMarkdownFilePrimaryAction`, `shouldUseMarkdownFileBrowserPrimaryAction`, `THREAD_LINK_NOT_FOUND`,
  `THREAD_LINK_LOOKUP_FAILED`, `CodexManagedRuntimeFields`, `isSettingsOverviewVisible`. The imports in
  `MarkdownFileLink.logic.ts` and `settingsSearch.ts` stay: dropping them would make
  `shouldOpenMarkdownFileLinkInBrowserByDefault` and `validateSettingsScopeSearch` new orphan items, and the seam audit
  fails on any new item (plan audit round 1).
- Ceilings lowered by hand to the new counts: `scripts/ratchets.json` `deep-relative-package` 16 -> 13 and
  `v1-seam-pkg-v1-imports` 101 -> 96; `scripts/unwired-seams-baseline.json` `ts-orphan-exports-and-stubs` 226 -> 219
  with the seven items removed. `--lower` and `--update-baseline` were not used, so no other ratchet moved.

Left on purpose: the 13 other component seam files import modules with their own logic (`state/models`,
`work-log/*`, `handoff`, `@goat2/shared/chartJson`, ...), so a partial retarget would not clear their per-file finding.
The eight other in-scope orphans are test hooks or components tests render (`ResponseReplyCard`, the live visual shell
exports, `searchSettings`, `clearGoat2PromptSuggestionsForTests` used by an `apps/mobile` test). The 13 remaining
deep-relative sites are outside `apps/web/src/components` (several in `apps/mobile`). The shim files stay: mobile and
other client-runtime files still import them. `file-lines-over-1000` was already 0.

## Numbers

| Ratchet | Before | After |
|---|---|---|
| `ts-orphan-exports-and-stubs` | 226 / 226 | 219 / 219 |
| `deep-relative-package` | 16 / 16 | 13 / 13 |
| `v1-seam-pkg-v1-imports` | 100 / 101 | 96 / 96 |
| `file-lines-over-1000` | 0 / 0 | 0 / 0 |
| first-frame JS gzip, largest start state | 2,907,638 B | 2,907,638 B |

Every start state's first-frame raw and gzip size is byte-identical before and after (threads 2,861,749 B gzip, split
thread 2,867,385 B, terminal drawer 2,907,638 B; entry 1,417,045 B).

## Verification

On the branch head after merging `origin/goat2` `82fa011ed0`, on a Linux lane machine:

- `pnpm run check:ratchets`: exit 0 (numbers above). `node scripts/audit-unwired-seams.ts`: exit 0, 219 / 219.
- `pnpm -r typecheck`: exit 0. `pnpm lint:oxlint`: exit 0, 0 diagnostics. `python3 scripts/check-frontend-layers.py`:
  ok, 0 new, 0 stale.
- `pnpm --filter @goat2/web build` and `node apps/web/scripts/check-entry-bundle.mjs`: exit 0, sizes above.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `apps/web` `vitest related --run --project unit` over the nine changed files: 350 files, 2,609 passed, 1 skipped,
  5 failed. The five (`imeGuards.test.tsx` x2, `settings/ProjectsSettingsPage.test.ts` hex hygiene,
  `threads/steerFlash.test.tsx` x2) fail the same way with the nine files restored to `origin/goat2`, so they predate
  this change.
- Plan: architect consultation (ALIGNED), audit round 1 GO-WITH-FIXES (the orphan trap above), round 2 PASS.

NOT RUN: Playwright e2e, the full `apps/web` unit suite beyond related tests, the GOAT Dev iPhone simulator (no
`apps/mobile` file changed).

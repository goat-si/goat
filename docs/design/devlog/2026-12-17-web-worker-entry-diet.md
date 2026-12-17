# Web worker assets and entry headroom

Measured on `2b516480b9090e541c5e1159fe2eef17b6d34cdf` and `1401983b462bb1e2ed03577f8932c3bcd3629138`.
The totals sum file lengths recursively in `apps/web/dist` after `pnpm --filter @goat2/web build`.
They cover the web payload only. The entry measurements use `node apps/web/scripts/check-entry-bundle.mjs`
(the new package script runs this same check). The entry is a subset of JS.

| Bytes | Base | After |
| --- | ---: | ---: |
| JS | 55,229,050 | 49,877,931 |
| MJS | 1,321,307 | 1,321,307 |
| Office WASM | 52,846,827 | 47,090,196 |
| Other WASM | 1,581,505 | 1,581,505 |
| Whole CJK fonts | 26,661,554 | 26,661,554 |
| Other compressed fonts | 4,693,742 | 4,693,742 |
| GLB | 12,077,064 | 12,077,064 |
| WOFF2 | 2,224,900 | 2,224,900 |
| CSS | 988,490 | 988,490 |
| Remaining files | 3,652,629 | 3,652,629 |
| **Total** | **161,277,068** | **150,169,318** |
| Entry raw | 4,827,837 | 4,734,820 |
| Entry gzip | 1,426,963 | 1,398,823 |

## Decisions at 1401983b46

- `apps/web/vite.config.ts:283` sets the diff library's worker flag in worker builds only. The main thread resolves
  grammars and passes them to workers. This drops the duplicate catalog while keeping the highlighting engines.
  No two complete files had identical hashes on the base. The duplicate grammars had different import wrappers.
- `apps/web/src/office/spreadsheet.worker.ts:44` makes the full engine choice explicit.
  `apps/web/vite.config.ts:247` removes the unused lean URL before asset discovery, with an error if requested.
  The full spreadsheet engine (6,677,459), word edit and parse engines (23,204,334 and 9,784,460),
  slides (6,935,006), package reader (409,202) and font support (79,735) stay local.
  The five CJK faces are distinct whole fonts. The existing build already excludes progressive slices.
- `apps/web/src/components/CommandPalette.tsx:24` keeps the original dialog mounted without importing autocomplete.
  Only sortable rows and markers import the drag animation. No global side-effect overrides or tooltip changes.
  The stylesheet scan includes the extracted frame. The entry stylesheet hash matches the base.
  Gzip headroom rose from 1,037 to 29,177 bytes. Threads with a terminal drawer still has only 4,555 bytes spare.

## Verification

- The entry isolation test first failed through the palette and autocomplete. After the split all five first-frame gates passed.
  `apps/web/scripts/check-entry-bundle.mjs:297` checks a representative grammar and both spreadsheet asset names.
- `pnpm --filter @goat2/web test src/test/entryIsolation.test.ts src/surfaces.shell.test.ts src/changes/ src/office/ src/palette/ src/sidebar/ src/lib/diffFileContents.test.ts --maxWorkers=4` passed 481 tests.
- `pnpm --filter @goat2/web test:browser src/changes/V1ChangesSurface.browser.test.tsx src/office/OfficeFilePreview.browser.test.tsx src/palette/v1CommandPalette.overlay.browser.test.tsx src/forge/Code.browser.test.tsx --no-file-parallelism` passed 33 tests.
- Production browser smoke with the demo shell and external requests denied showed two syntax-highlighted files,
  focused the palette search and closed it with Escape. The built spreadsheet worker opened the two-sheet fixture.
- `node --test apps/web/scripts/check-entry-bundle.test.mjs` passed 16 tests. Web typecheck, `pnpm lint:oxlint`,
  `pnpm check:ratchets`, frontend layers, discipline and diff whitespace checks passed.
- Additional `node apps/web/scripts/check-web-flat.mjs` and its test suite failed identically on both revisions
  (10 passed, 1 failed). The existing `apps/web/src/voice/LiveHeader.tsx` width utilities are outside the scan.
  That surface belongs to a separate lane.

NOT RUN: Native builds, packaged archive measurement, full workspace suites and hosted CI.

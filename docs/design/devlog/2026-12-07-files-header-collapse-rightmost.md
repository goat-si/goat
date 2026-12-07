# Files header: collapse/expand-all is the rightmost control

## Goal
In the Files panel header (refresh, Search files, keyboard shortcuts, collapse/expand-all) the
collapse/expand-all button is always the last control whenever it is shown (owner request, 2026-12-07).

## Baseline & Audit Evidence
- Baseline `origin/goat2` 2f5a80f6e1. Observed: `apps/web/src/v1/components/files/FileBrowserPanel.tsx`
  rendered RefreshFilesButton, FileSearchField, the collapse/expand-all Tooltip button (only when
  `directoryPaths.length > 0 && !hostFolder`), then `<FileShortcutsHelp />`, so the keyboard icon sat to its right.
- Other collapse/expand-all controls (inferred from reading code at 2f5a80f6e1):
  - `apps/web/src/v1/components/diffs/DiffFileTree.tsx` Files header: already ends with collapse/expand-all. Unchanged.
  - `apps/web/src/v1/seam/components/chat/ChangedFilesTree.tsx`: a changed-files card in the chat timeline
    (collapse, then Open diff). Different kind of header. Unchanged.
  - `apps/web/src/v1/components/DiffPanel.tsx`, `apps/web/src/v1/components/pullRequest/PullRequestCodeTab.tsx`:
    diff toolbars that fold whole file diffs, followed by layout, wrap and tree toggles. Different kind of header. Unchanged.
  - `apps/web/src/v1/components/files/FileViewMenu.tsx` uses FileShortcutsHelp in the open-file header, which has no
    collapse/expand-all control. Unchanged.

## Decisions
- Move `<FileShortcutsHelp />` before the collapse/expand-all button in FileBrowserPanel (lane FC).
- FileBrowserPanel is a recorded v1 adaptation: new SHA-256 in `scripts/v1-lift.d/files.txt`, row in `docs/PROVENANCE.md`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_files_collapse_right | lane FC | header order + test | see the PR (2026-12-07) |

## Verification Proofs
- New test `V1FilesSurface.browser.test.tsx` "keeps collapse/expand-all as the last control in the Files header, after
  the keyboard help": failed on 2f5a80f6e1 (last control was "File keyboard shortcuts"), passes after the change; the
  whole file passes (20/20, Chromium).
- `python3 scripts/v1-lift.py --check`: 0 problems. `pnpm -r typecheck`: pass. `pnpm check:ratchets`: pass.
- NOT RUN: full CI lanes (manual batch only); a packaged-app visual check (the screenshots come from the Chromium test render).

## Open Gaps
None.

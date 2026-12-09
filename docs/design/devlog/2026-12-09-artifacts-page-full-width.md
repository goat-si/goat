# Artifacts page: open artifact fills the main area

## Goal

On the Artifacts page (rail destination "artifacts"), an open artifact fills the whole main area. The empty well shows
only while no artifact is open, and closing the last tab brings it back. In a thread, chat or bot view, an artifact
still opens in the capped, resizable right side panel beside the chat, with Maximize.

## Baseline & Audit Evidence

Baseline `1eb7357536` (origin/goat2, 2026-12-09). Inferred from reading code:

- `apps/web/src/artifacts/ArtifactsMode.tsx:204-217` kept `artifact-well-empty` visible beside the panel unless the
  saved Maximize was on (`chatAway = panelInline && panel.maximized`), and gave the panel column `flex: none`.
- `apps/web/src/v1/components/preview/PreviewPanelShell.tsx` sizes an inline panel to the stored side-panel width
  (default 540px, capped at row width minus 360px) with a left resize handle unless `maximized`.
- `V1ThreadRightPanel` turned into a bottom sheet below 980px (`RIGHT_PANEL_INLINE_LAYOUT_MEDIA_QUERY`).
- `apps/web/e2e/artifacts.spec.ts` asserted the old layout (well visible beside the open panel).

## Decisions

- Owner (2026-12-09 brief): the Artifacts page has no chat, so the viewer takes the full main area; thread, chat and bot
  side panels stay unchanged.
- `V1ThreadRightPanel` gets an opt-in `fullPane` prop (also declared in `seam/goat2/surfaces.types.ts`). It renders
  the frame's maximized layout whenever open (flex-1, width 100%, no resize handle), never turns into a sheet, and
  hides the Maximize control. The collapse toggle stays and returns the page to the empty well. The saved Maximize
  flag is not written, so nothing leaks into the stored panel state.
- `ArtifactsMode` renders the empty well only while the panel is closed and passes `fullPane`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_artifacts_page_full_width` | artifacts page fix lane | ArtifactsMode + V1ThreadRightPanel fullPane + tests | see PR (2026-12-09) |

## Verification Proofs

Observed on the branch tip before the PR was opened (Linux, Chromium):

- `vitest --project unit src/artifacts/ src/v1/seam/goat2/rightPanel/` -> 7 files, 19 tests passed.
- `vitest --project browser src/v1/seam/goat2/rightPanel/ src/artifacts/` -> 6 files, 44 tests passed (two new
  fullPane layout tests in `V1ThreadRightPanel.browser.test.tsx`).
- `playwright test e2e/artifacts.spec.ts` -> 8 passed (the page test now checks the full-width panel, no handle or
  Maximize, two tabs, inline at 900px, and the well returning after closing every tab; the thread sidebar test checks
  that the side panel keeps its cap, handle and Maximize).
- `pnpm --filter @goat2/web typecheck` -> exit 0.

## Open Gaps

- None known. A post-merge look on the desktop app (macOS) confirms the title-bar inset when the sidebar is collapsed.

# Wave 6A Audit Bundle B: web invariant silhouettes and one control grammar

## Goal

Four web surfaces keep their outline while their data changes, and each uses one control grammar:

- The command palette keeps one height for a long list, a short list and the empty state.
- The Diff panel toolbar keeps every control in a fixed slot (disabled when there is nothing to act on) and draws
  all of them as 28px ghost controls, grouped actions | layout | view options.
- Media Studio keeps its Ratio, Quality and Length options in place for a model with no choices (dimmed Auto,
  "Set by the model"), and its providers pane fits the studio instead of a fixed 288px column.
- The Usage header puts the view switch and the provider filter in the same recessed segmented tray.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `63f13bd116` (2026-12-18). Audit items PHIL-04, PHIL-05 and PHIL-07 were reported by the
Wave 6A coordinator; the findings below were observed on the baseline by reading code and by fake-host captures.

- `apps/web/src/components/CommandPaletteContent.tsx:68-75`: the list panel had only a max height, so the dialog
  shrank to the results (observed 308px for the empty state against the 420px dialog maximum).
- `apps/web/src/components/CommandPaletteResults.tsx:52-55`: the empty state was a `py-10` line.
- `apps/web/src/components/DiffPanel.tsx:990-1110`: refresh, collapse, test-file and file-tree controls mounted only
  when they had data, and the stacked/split segmented control sat between ghost buttons and ghost toggles.
- `apps/web/src/slot-features/media-studio/MediaPromptBar.tsx:183-200`, `MediaStudioMode.tsx:179-190`, `MediaStudioOptions.tsx:127,162`:
  ratio, quality and length controls returned null when the model had no choices.
- `apps/web/src/media-gen/media-studio.css:1515-1520`: the providers pane was `flex: 0 0 288px` in a content box, so it took
  313px and squeezed the stage at a 768px window (the prompt bar's Generate button overlapped its chips).
- `apps/web/src/usage/UsageHeader.tsx:116-149`: a segmented view switch next to an outline dropdown button that also
  disappeared below two providers. Inferred from code: in the app `UsageMode` always passes
  `hideNavigationControls`, so these two controls render only when `V1UsageScreen` runs standalone.

## Decisions

- Palette: the list panel gets a definite height (`h-[min(28rem,70vh)]`); the dialog's `max-h-105` trims it, which
  matches the fixed `h-105` the content-search mode already uses. The empty message is centred in that panel.
- Diff toolbar: the stacked/split pair stays a single-choice toggle group (same labels, `aria-pressed` and keyboard
  behaviour) but draws as two ghost toggles, the same grammar as wrap, whitespace, tests and tree. Two vertical
  separators group the strip; control order is unchanged. Disabled ghost toggles use the same 64% dim as disabled
  ghost buttons. The pull request Code tab's own layout control (`PullRequestCodeTab.tsx`) is outside this bundle.
- Media Studio: an unavailable option renders a dimmed, `aria-disabled` Auto chip (still focusable, so its hint can
  say "Set by the model"); the sidebar shows the same dimmed Auto with the note. New key
  `mediaGen.studio.setByModel` in all nine locales.
- Providers pane: border-box, `flex: 0 0 clamp(240px, 30cqi, 288px)` against the studio body (a size container). Below a
  720px studio body the pane takes the studio's whole width and the stage is hidden until the pane closes. The first
  version laid the pane over the stage as a sheet; the C-Gate review (P2) noted that the covered prompt bar stayed in
  the focus order and its menus opened under the sheet, so the pane now replaces the stage instead.
- Usage header: the provider filter trigger uses the segmented toggle style inside the same recessed tray as the view
  switch, and stays in place disabled with fewer than two providers (enabled while a filter hides one).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `wave6a-bundle-b-web-silhouette` | Wave 6A Bundle B lane | the files above, four new tests, this entry | see the pull request (2026-12-18) |

## Verification Proofs

Observed on the branch before the pull request opened:

- New tests, red on the baseline and green on the branch:
  `apps/web/src/palette/commandPaletteSilhouette.browser.test.tsx` (2),
  `apps/web/src/MediaStudioSilhouette.browser.test.tsx` (2),
  `apps/web/src/changes/DiffPanelToolbar.test.tsx` (3), `apps/web/src/usage/UsageHeader.controls.test.tsx` (3).
- `vitest --project unit --project unit-compiled` on palette, usage, changes, media-gen, media-studio and usage components:
  51 files, 280 tests passed. `vitest --project browser` on Media Studio, palette, changes and forge Code: 12 files,
  57 tests passed.
- Playwright fake-host specs palette-search, add-project-palette, feature-slots, usage, changed-files-details,
  worktree-diff-cwd and changes-staged-scopes: 19 passed, 2 skipped by their own conditions.
- `pnpm --filter @goat2/web typecheck`, `pnpm lint:oxlint`, `node apps/web/scripts/check-web-flat.mjs`,
  `pnpm check:i18n` exited 0.
- Light and Dark captures at 2x from the fake host, before and after, are on the pull request (no images committed).

## Open Gaps

- The Media Studio Generate button still uses `SparkleIcon`, which the icon rules (`ICON-SYSTEM-01`) forbid; it is outside
  this bundle's file scope and is left for a follow-up.
- `PullRequestCodeTab.tsx` keeps the segmented stacked/split control; aligning it with the Diff panel is a follow-up.

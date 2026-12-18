# Wave 6A Bundle A — web status hues and Default Is Silent (`PHIL-02`, `PHIL-03`)

## Goal

Status marks on seven web surfaces stop using decorative hues (teal, blue, green, violet, emerald, amber) and stay
silent at their default state. Running and queued work reads in neutral ink, needs-you keeps its signal blue
(`--signal-needs`), and a real failure keeps danger red. Source: rows A1-A8 of
`docs/design/devlog/2026-12-18-goat-design-philosophy-full-audit.md` (PR #6345, head `332ed44a15`).

## Baseline & Audit Evidence

- Base: `origin/goat2` `63f13bd116` (observed with `git rev-parse origin/goat2` on 2026-12-18).
- Every audited line was reopened at that commit. Four files live in neighbouring folders, not where the lane brief
  named them: `apps/web/src/components/ThreadStatusIndicators.tsx`, `apps/web/src/components/chat/ThreadAutomationsPanel.tsx`,
  `apps/web/src/components/chat/ComposerTasksBadge.tsx` and `apps/web/src/components/settings/ProviderModelsSection.tsx`.

## Changes

| Row | File | Before | After |
|---|---|---|---|
| A1 | `components/ThreadStatusIndicators.tsx` `terminalStatusFromRunningIds` | teal glyph | `text-muted-foreground`, the existing reduced-motion-gated pulse stays |
| A2 | `components/ThreadStatusIndicators.tsx` settled search PR number | hover turns zinc, green, violet or red per state | hover to `text-foreground` for every state, the glyph and label carry the state |
| A3 | `agents/V1AgentsDetailsSection.tsx` lineage dots and counts | blue running dot and "N running" text, green done dot, gray idle dot | needs-you `bg-info`, running and queued `bg-(--fg-muted)`, failed `bg-destructive`, finished and idle rows show no dot, "N running" in muted ink |
| A4 | `components/chat/ThreadAutomationsPanel.tsx` | a colored dot and a bordered badge on every row, "Ready" and "Active" included | idle and success rows show nothing, running and paused as muted text, failed as `text-destructive`, no dot, no border |
| A5 | `components/chat/TurnArtifactCards.tsx` | green "Created"/"Saved", blue "Updated", gray "Offline" dot | muted text only |
| A6 | `components/chat/ComposerTasksBadge.tsx` | 3px green and ink bars, green "N/N" when done, green check icons | one recessed `--surface-bevel-outer` track with `--fg-primary` finished and `--fg-faint` running segments, uncolored count, muted check icons |
| A7 | `components/settings/ProviderModelsSection.tsx` | amber filled favorite star | `fill-current text-foreground` |
| A8 | `composer/ComposerTriggerMenu.tsx` | raw `bg-emerald-500` running dot, raw `text-amber-500` shield | `bg-(--fg-muted)` dot, `text-(--signal-warning)` shield |

## Decisions

- Failed lineage dots and the failed automation label stay red. The audit row A3 says failed should be neutral ink, but
  the lane brief keeps danger red for real failures, and the sidebar already shows a failed thread in
  `text-destructive-foreground` (`components/Sidebar.logic.ts:1481`).
- Running lineage work uses a neutral static dot instead of the stepped spinner ring the audit suggests. A spinner
  inside the 8px corner badge would add a second moving mark per row in Thread Details.
- Artifact cards keep their "Created", "Updated", "Saved" and "Offline" words (the audit drops only the dots). The e2e
  specs in `apps/web/e2e/artifacts.spec.ts` read those words.
- Left for a follow-up because they are outside this bundle's files: the sidebar "Plan Ready" violet and "Completed"
  green pills (`components/Sidebar.logic.ts:1497-1510`) and the sidebar launch-group dots that
  `sidebar/sidebarPrioritySort.test.tsx:306-314` pins to `bg-info` and `bg-success`.

## Verification (observed on the branch head)

- Red first: with the seven production files reset to the base, 9 of the 16 focused tests fail, with the change all pass.
- `vitest --project unit` over `src/agents`, `src/details`, `src/components/sidebar`, `detailsDocks.test.tsx`,
  `statusHueSilence.test.tsx`, `UnifiedComposerMentions.test.tsx`, `ComposerTriggerMenu.test.tsx` and
  `sidebarPrioritySort.test.tsx`: 39 files, 314 tests passed.
- `vitest --project browser` over `ComposerStatusBanners`, `recessedPrecisionArtifactsComposer` and
  `rowTooltipLocale`: 3 files, 13 tests passed.
- `pnpm --filter @goat2/web typecheck`, `pnpm check:ratchets`, `pnpm lint:oxlint`,
  `node apps/web/scripts/check-web-flat.mjs` and `pnpm check:i18n`: all exit 0.
- Light and Dark screenshots at 2x of all eight rows before and after, from a scratch Vitest browser gallery that is
  not committed. They are attached to the PR.
- NOT RUN: the full `@goat2/web` unit and browser suites (CI `ci:web` runs them), Playwright e2e.

## Review

Independent C-Gate review of `07707f7389` (Codex `gpt-6.1-terra`, high): `VERDICT: PASS`, 0 P0, 0 P1.

- P3 (fix forward): `statusHueSilence.test.tsx` checks class names and source text, so it cannot catch a class that
  Tailwind does not generate or a contrast drop. A computed-style browser test needs Tailwind in the Vitest browser
  project, which does not process CSS today (`apps/web/vitest.config.ts`). Left open.
- GOAT 1 gap that predates this change: GOAT 1 (`916b5ccc1b2`) gives each automation row a tooltip with the full title,
  schedule and last-run label (`apps/web/src/components/chat/ThreadAutomationsPanel.tsx:194-210` there). GOAT 2 has none.
  Left open.


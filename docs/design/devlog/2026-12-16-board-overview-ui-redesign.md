# 2026-12-16 — Board Overview UI Redesign

- **Base:** `origin/goat2` (`0b6aca771e9`)
- **Branch:** `goat2_polish_board_overview_ui`
- **Area:** `apps/web/src/board/`, `apps/web/src/features/board/`, `apps/web/src/i18n/translations/*/board.json`

## Problem

On busy multi-agent coordination boards, the Board Overview pane became noisy and hard to scan:
1. Repeated unresolved `blocked` / `urgent` posts from the same worker stacked vertically, pushing `Outcomes` and `Members` off the initial viewport.
2. Remote member cards keyed with a machine prefix did not resolve in `cards[threadKey]`, displaying raw 36-character `thr_<hex>` identifiers across every attention row and member row.
3. The top Goal area lacked visual hierarchy and at-a-glance status metrics, outcome cards showed raw `[tag]` prefixes inline in narrow columns, member rows were flat with no active-first sorting, and the bottom scroll padding (`32px`) let the last card clip behind the right panel's bottom `Spaces` chip.

## Changes

- **Pure presentation helpers (`apps/web/src/board/boardPresentation.ts`)**:
  - `resolveMemberCard` & `resolveMemberLabel`: resolve direct keys first, then fall back to matching `card.id` for machine-scoped remote thread cards; abbreviate unresolved `thr_<hex>` IDs (`thr_04b1…4a64`) in monospace with the full ID preserved on `data-raw-id`.
  - `partitionAttentionItems`: keep the newest/highest-priority unresolved item per author at the top (capped at 3 rows) and fold repeated-author or excess items behind a one-click `Show N more` / `Show fewer` toggle with a `+N` author count pill. Core `boardModel.ts` `attentionItems()` semantics and tab counts stay untouched.
  - `splitOutcomeTag`: render optional leading `[tag]` prefixes as neutral pills without mutating the underlying `BoardOutcome` contract.
  - `sortBoardMembers`: order working members first, then board owner (`Lead`), then idle members while preserving arrival order within each group.
- **Goal Hero Card & Layered Neutral Styling (`BoardOverview.tsx`, `AttentionStrip.tsx`, `OutcomeCard.tsx`, `BoardTimeline.tsx`, `board.css`)**:
  - Added a recessed Goal Hero Card with an uppercase `GOAL` eyebrow, `Edit plan` trigger, and a hairline summary strip (`N working` · `M members` · `Outcomes K` · `Needs you N`).
  - Replaced flat borders with Recessed Precision tokens only (zero raw hex, zero side-accent bars, zero gradients, color reserved strictly for live blue / danger signals).
  - Subscribed `Overview` to a primitive member title + active-run fingerprint via `useSyncExternalStore` (avoiding whole-map subscriptions).
  - Increased bottom scroll clearance to `64px` so bottom cards never collide with the right-panel `Spaces` chip.
  - Updated `useMemberCard` (`apps/web/src/features/board/boardClient.ts`) to share the scoped `card.id` lookup.
- **i18n (`apps/web/src/i18n/translations/{en,ko,de,es,fr,ja,pt-BR,ru,zh}/board.json`)**:
  - Added `board.ownerRole`, `board.runningSummary`, `board.showLessAttention`, `board.showMoreAttention` across all 9 locales.

## Verification

- Unit + Chromium browser tests: `pnpm --filter @goat2/web exec vitest run src/board/ src/features/board/` (11 files, 56 tests, including Light & Dark `580x920` Chromium renders in `BoardOverview.browser.test.tsx`).
- Visual audit: inspected rendered Light & Dark screenshots (`.vitest/board/overview-{light,dark}.png`) for contrast, spacing, 3-row fold, tag pill clarity, and zero horizontal overflow.
- Gates: `pnpm --filter @goat2/web typecheck`, `pnpm --filter @goat2/web exec oxlint src/board src/features/board`, `pnpm check:i18n`, `pnpm check:ratchets`, `node scripts/check-discipline.ts`.
- `NOT RUN:` full workspace `vitest` suite, opt-in `ci:web` label (owner directive: Fast CI only for this PR; full suite runs in release `ci:full`).

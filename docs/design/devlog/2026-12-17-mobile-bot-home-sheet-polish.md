# Mobile Bot Home sheet: header, pool card, rhythm, Korean task rows, routines

## Goal

The bot's Home sheet on the phone (홈 / 보관함, opened from the bot chat's chip) reads as one designed surface:
one header row, one row for the primary computer while it is the one answering, one card grammar, task rows in
the person's language with one trailing control, and a New routine action that never sits beside copy saying
routines are created on desktop. Class C3 (UI across the bot sheet's modules plus the nine catalogs).

## Baseline & Audit Evidence

Base `c4cd423907fc5979bfb01af3fe264875222c1eaf` (origin/goat2). Evidence: the owner's iPhone screenshot of a Korean
Home sheet (reported, 2026-12-17) and the code at that base (observed):

- `apps/mobile/src/features/goat-bot/MobileBotWork.tsx:886-905`: `닫기` alone in a 56pt row; the tabs were list entry 1
  (`mobileBotHomeItems.tsx:26-58`), a 44pt `rounded-full bg-goat-bot-message` blob around a one-glyph label.
- `apps/mobile/src/features/goat-bot/pool/PoolPrimaryCard.tsx:103-128`: an answering row and a primary row always,
  also when `poolAvailability(brain).kind === "primary"` (`packages/goat2-client/src/appState/poolBrain.ts:145-158`).
- Three card grammars and two label-to-card gaps (0 and 8) on one sheet; a bordered pill in the card's own colour
  inside a bordered card (`MobileBotSuggested.tsx:86-103`); rows with `border-b` on their last row.
- Task rows took English from the shared readers: `presentTaskStatus` and `goatBotTaskWait`
  (`packages/client-runtime/src/goatBot/readers.ts:34-56`, `activity.ts:182-209`), `goatBotRowTime`
  (`packages/goat2-client/src/shared/goatBotRowTime.ts`), literal `"Unread"`, `"Coding"`, `"Chore"` in
  `MobileBotWorkRow.tsx`; each row ended with a chevron followed by the menu's `…` text glyph.
- `MobileBotWork.tsx:714-721` always put a bordered `New routine` pill in the Routines label while
  `MobileBotRoutines.tsx:118` told a GOAT 2 paired phone "Create, edit, or delete routines on desktop." New routine
  drafts `Set up a routine: ` into the chat (`goatBotDraftRequests.ts`); the chat's + menu offers it on every host and
  the bot creates the schedule (`crates/goat2-host-mcp-dispatch/src/core/mcp_ops/schedules.rs:214-225,261-287`,
  read by the plan auditor). The action was true; the copy was not.

## Decisions

- **Header.** `MobileBotSheetHeader` (`mobileBotHomeControls.tsx`) sits above the list: the 36x4 grab bar on iOS, then one
  44pt row with Close, the Home / Library control and Edit. The tabs left the list, so nothing sticks inside it and
  the scroll clearance fell from 56 to 8. The header hides from touch and assistive tech while a peek or board
  covers the sheet, as the list did for the tabs.
- **Segmented control.** Plain views, no native control: a hairline capsule track with one raised pill; each segment
  is a real 44pt (48dp) box around a 30pt pill. The Library filter uses the same control.
- **Pool card.** `poolPrimaryRows`: one row exactly when the awake primary is the machine answering; stand-in,
  waiting, starting and elsewhere keep two rows. The single row's spoken label keeps both facts.
- **Rhythm.** `sectionLabel` now renders `MobileBotSectionHeader` (a 44pt row, title 8pt above its card); cards are
  radius 16 with a hairline rim and a 16pt inset; dividers sit between rows only. Section actions are text on the
  title's baseline inside a full target. Action chips are the sheet's surface with a hairline rim instead of a second
  outline in the card's colour.
- **Task rows.** `mobileBotTaskCopy.ts` maps each finite answer of the shared readers to a catalog string (status,
  wait reason, row time, kind, pull request state and names, attention parts). English output is pinned equal to the
  shared readers; unknown future text passes through. The row has one trailing control, the 44pt menu.
- **Routines.** `mobileBotRoutineEntry` decides the header action, the form, the empty card's next step and the
  desktop note together: New routine follows the chat; only the structural check-in form, editing and deleting are
  desktop-only on a GOAT 2 paired phone.
- **Shared packages untouched.** Web keeps its own strings; this slice maps on the phone.

## Verification

Head: recorded in the PR. Observed on the lane machine, 2026-12-17:

- `pnpm exec vp test run --project unit --project react src/features/goat-bot src/features/routines src/i18n`
  (from `apps/mobile`): 183 files, 1752 tests passed.
- `pnpm --filter @goat/mobile typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets`, `node scripts/check-discipline.ts`,
  `git diff --check`: exit 0.
- Plan audit by an independent reviewer: NEAR-PASS, six P1 findings folded before build (section wiring, real touch
  bounds, pull request and earlier-row English, two pinned offsets, header under overlays, simulator proof required).

Simulator proof (Release Hermes, paired scratch host, Korean and English, light and dark) and the exact-head
review are recorded in the PR.

## Open

- Still English on the phone, from shared readers or unlisted literals: tool-step labels in the task peek
  (`mobileBotPeekPresentation.ts`), `diagnoseGoatBot` status-card lines, `botRoutineRows` schedule and run text,
  snooze choices, the check-in form's weekday and description lines, the new-bot naming row, chat file labels.
- `apps/web` Bot Home's pool card still draws both rows for the awake primary.

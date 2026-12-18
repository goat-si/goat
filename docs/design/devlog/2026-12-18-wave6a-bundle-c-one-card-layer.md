# Wave 6A Bundle C — one card layer: no nested boxes or pill soup (PHIL-01 / PHIL-05)

## Goal
Six web surfaces drew a bordered box or bordered pill inside an already bordered card or composer. Each now keeps
the card as its only bordered layer and separates inner content by tone, hairline or plain text (DESIGN.md
"NO 6 Nested Settings / Inspector Subcards", `FE-PILL-NEST-01`, `INV-03`). Web only, no host, contract or Rust change.

## Baseline
- Base: `origin/goat2` `63f13bd116` (fetched 2026-12-18).

## Changes
| Surface | File | Before | After |
|---|---|---|---|
| Inbox decision and question options | `apps/web/src/inbox/inbox.css` | `1px` bordered option boxes inside `.goat2-inbox-card`, a bordered "Recommended" tag inside them | borderless options on `--surface-code-well`, `--surface-row-hover` on hover (`0ms` enter, `90ms` leave); selected keeps the app-wide `[data-selected="true"]` fill; a tag inside an option is a tonal label |
| Computer use > Cursor | `apps/web/src/settings/ComputerUseCursorSettingsCard.tsx`, `computerUseCursorCard.css` | switch, segmented Minimal/Always, switch, chip + disabled switch; no keyboard focus ring on the switches | three switches (Name label became "Always show name": on = `always`, off = `minimal`) with a `:focus-visible` ring; Reduce motion shows its OS-followed value as muted text; saving/loading/offline chips became muted text |
| Voice > Local speech models | `apps/web/src/settings/VoiceSettingsPage.tsx` | one bordered box per model | one borderless recessed tray with hairline row dividers; the empty state uses the same tray |
| Connector approvals | `apps/web/src/settings/connectors/ConnectorApprovalCard.tsx` | bordered field box and bordered body box; outline/warning badges for tool counts | draft: one borderless tray (fields, hairline, body); install: borderless field tray; tool counts as `3 read · 1 write · 1 external send` text, the external-send count in `text-warning-foreground` |
| Usage > account machines | `apps/web/src/usage/AccountQuotaDistribution.tsx` | bordered machine pills and "+N more" pill | borderless text buttons, `--surface-row-hover` on hover; the online dot stays |
| Composer usage warning | `apps/web/src/composer/V1ThreadComposer.tsx` | tinted bordered `rounded-full` chip | quiet inline text (muted for warning, ink for exhausted) with a `--signal-warning` / `--signal-danger` dot, tonal hover only |

Copy: `cua.cursorSettings.nameLabelTitle` / `nameLabelDescription` rewritten for the switch in all 9 locales; the
unused `nameLabelMinimal` / `nameLabelAlways` keys and `cuaCopy.ts` fields removed.

## Decisions
- The name label has two values, so it became a switch like its neighbours. The stored setting is unchanged
  (`cursorNameLabel: "minimal" | "always"`), so hosts and other clients read it as before.
- Reduce motion cannot be changed here (it follows the OS), so a disabled switch next to a chip said the same thing
  twice; the value text alone remains, with `data-cua-reduce-motion` kept.
- The "Recommended" tag's classes live in `InboxDecisionCard.tsx`, outside this bundle's file list, so `inbox.css`
  styles it as a tonal label whenever it sits inside `.goat2-inbox-option`.
- Left for their owners: the voice engine detail and live-voice notices that still use `SUBTLE_BOX_STYLE`
  (`VoiceSettingsPage.tsx` outside the models card), and the connector header badges (security signals stay visible).

## Verification
- Red first: with the six source files and copy reverted and the new tests kept, 9 unit tests in 6 files and the inbox
  browser assertion failed (`expected '1px' to be '0px'`); with the change all pass.
- `pnpm exec vitest run --project unit` on the 10 touched or related test files: 62 passed.
- `pnpm exec vitest run --project unit-compiled` (cursor locale, V1ThreadComposer, usage): 26 passed.
- `pnpm exec vitest run --project browser src/inbox/InboxScreen.browser.test.tsx
  src/settings/ComputerUseCursorSettingsCard.browser.test.tsx`: 3 passed. The new keyboard-focus test failed without
  `computerUseCursorCard.css` (`expected 'none' to be 'solid'`).
- Independent C-Gate (Codex `gpt-6.1-terra`, high): PASS, 0 P0 / 0 P1. Its two P2s (switch focus ring, Recommended
  tag border) and one P3 (hex fallbacks in the new inbox declarations) are fixed in the second commit.
- `pnpm --filter @goat2/web typecheck`, `pnpm check:ratchets`, `pnpm lint:oxlint`, `pnpm check:i18n`,
  `node apps/web/scripts/check-web-flat.mjs`: exit 0.
- Light and Dark 2x before/after captures of all six surfaces (uncommitted Vitest browser harness at
  `deviceScaleFactor: 2`), uploaded to the PR.
- NOT RUN: full `pnpm --filter @goat2/web test` suite locally (the PR's `ci:web` jobs run it).


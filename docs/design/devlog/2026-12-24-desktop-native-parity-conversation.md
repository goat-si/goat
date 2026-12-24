# Conversation in the corner scale (lane C)

Lane C of [2026-12-24-desktop-native-parity.md](./2026-12-24-desktop-native-parity.md). Base 58e4140395. Canon: DESIGN.md §2.3 and §5.1. Positions, order, words and shortcuts stay.

## What changed

- **One source for the composer corner.** Every place that read `var(--goat2-composer-radius, var(--well-radius, 14px))` reads `--radius-composer`. The card inside the 1px rim is one pixel smaller, so the outer edge is 20px with and without an attached banner. `--well-radius` stays 14.
- **Appearance corner setting.** Sharp and soft now set `--radius-composer` and `--radius-bubble`. Soft was 20px, which is the new default, so it is 24px now and still rounder than the default. Sharp stays 6px.
- **New chat strip.** It reaches 8px behind the card, so the rounder corner shows no gap beside it. The padding gives the 8px back and the row does not move.
- **Request drawer.** Inside a composer the card draws the edge and the drawer keeps one hairline above the input. Before, two edges ran side by side. The approval keeps its sign and label in the warning color, without the orange fill.
- **Cards.** Plan, handoff, secret and tool cards use `--radius-card`. One filled button per card, the others use the quiet fill of `dock/requestCardStyles.ts`. A handoff that cannot be taken over fills its complete button. Options use `--radius-control` and `--surface-row-selected`.
- **Bubble.** `--radius-bubble`, in threads and bot chat. Bot chat CSS finds the bubble by `data-user-message-bubble` instead of a corner class.

## Decisions

- One-line rows (secret receipt, "answered elsewhere", Computer Use strip) use `--radius-control`. At 16px a 32px row is a capsule.
- "Next question", "Submit answer", "Refine" and "Implement" were capsules and use `--radius-control`.
- `ThreadDetailsCard.tsx` already has a 16px corner and is unchanged.

## Left for others

- The corner setting does not scale `--radius-control`, `--radius-row`, `--radius-menu` and `--radius-card` yet (lane A).
- The dots of "Approval waiting" and "Waiting for you" are still blue. The canon says amber for what needs the person.

## Proof

On e5898589bd, a Mac Studio, 2026-12-24.

- `pnpm --filter @goat2/web typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `pnpm check:frontend` and `node scripts/check-discipline.ts` pass.
- Browser tests: 1433 of 1433 pass.
- Unit tests: 11067 pass, 3 skipped, 1 failed. `deferredPreviewSessionStack.test.tsx` hit its 5s limit in the full run and passes 3 of 3 alone, on the base too.
- Five Playwright specs that touch the composer: 13 pass, 12 fail. The same 12 fail on 58e4140395.
- Looked at in light and dark at 1440x900 and 1024x768, 2x: one line, many lines, attachments, approval, question, several requests, secret, handoff, Computer Use, code cell, sign-in, queue, new chat, bot chat, side chat, and the sharp, soft, docked and minimal styles.
- NOT RUN: the other Playwright specs, the packaged desktop app, Windows and Linux, the five other palettes.
- NOT RUN: captures of the handoff, secret and tool cards outside the composer (tests only).

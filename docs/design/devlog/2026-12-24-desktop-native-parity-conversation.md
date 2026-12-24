# Conversation in the corner scale (lane C)

Lane C of [2026-12-24-desktop-native-parity.md](./2026-12-24-desktop-native-parity.md). Base 58e4140395. Canon: DESIGN.md §2.3 and §5.1. Positions, order, words and shortcuts stay.

## What changed

- **One source for the composer corner.** Every place that read `var(--goat2-composer-radius, var(--well-radius, 14px))` reads `--radius-composer`. The card inside the 1px rim is one pixel smaller, so the outer edge is 20px with and without an attached banner. `--well-radius` stays 14.
- **Appearance corner setting.** Sharp and soft now set `--radius-composer` and `--radius-bubble`. Soft was 20px, which is the new default, so it is 24px now and still rounder than the default. Sharp stays 6px.
- **New chat strip.** It reaches 8px behind the card, so the rounder corner shows no gap beside it. The padding gives the 8px back and the row does not move.
- **Request drawer.** Inside a composer the card draws the edge and the drawer keeps one hairline above the input. Before, two edges ran side by side. The approval keeps its sign and label in the warning color, without the orange fill.
- **Cards.** Plan, handoff, secret and MCP app cards use `--radius-card`. One filled button per card, the others use the quiet fill of `dock/requestCardStyles.ts`. A handoff that cannot be taken over fills its complete button. Options use `--radius-control` and `--surface-row-selected`.
- **Bubble.** `--radius-bubble`, in threads and bot chat. Bot chat CSS finds the bubble by `data-user-message-bubble` instead of a corner class.

## Decisions

- One-line rows (secret receipt, "answered elsewhere", Computer Use strip) use `--radius-control`. At 16px a 32px row is a capsule.
- "Next question", "Submit answer", "Refine" and "Implement" were capsules and use `--radius-control`.
- `ThreadDetailsCard.tsx` already has a 16px corner and is unchanged.

## Left for others

- The corner setting does not scale `--radius-control`, `--radius-row`, `--radius-menu` and `--radius-card` yet (lane A).

## Proof

On e5898589bd, a Mac Studio, 2026-12-24.

- `pnpm --filter @goat2/web typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `pnpm check:frontend` and `node scripts/check-discipline.ts` pass.
- Browser tests: 1433 of 1433 pass.
- Unit tests: 11067 pass, 3 skipped, 1 failed. `deferredPreviewSessionStack.test.tsx` hit its 5s limit in the full run and passes 3 of 3 alone, on the base too.
- Five Playwright specs that touch the composer: 13 pass, 12 fail. The same 12 fail on 58e4140395.
- Looked at in light and dark at 1440x900 and 1024x768, 2x: one line, many lines, attachments, approval, question, several requests, secret, handoff, Computer Use, code cell, sign-in, queue, new chat, bot chat, side chat, and the sharp, soft, docked and minimal styles.
- NOT RUN: the other Playwright specs, the packaged desktop app, Windows and Linux, the five other palettes.
- NOT RUN: captures of the handoff, secret and tool cards outside the composer (tests only).

## Second round, on 649fb5b07d

- The work log stays as it was, so `ToolCallCard.tsx` is back at 10px and `ComputerUseRunCard.tsx` at `rounded-lg`.
- In the open list of several requests, every request has 10px above and below. Bodies that bring their own space are not padded twice.
- The dots of "Approval waiting" and "Waiting for you" are amber since lane A. The dot on the model icon is a different signal and is unchanged. It says that the provider needs setup, blue for sign in or install and red for repair (`providers/modelPickerStatus.tsx`).

Proof on this state: type check, ratchets, i18n and discipline pass. 1025 of 1025 unit tests in the touched folders pass. In 77 browser test files, two tests of `AgentTimelineSection.browser.test.tsx` fail, and they fail on 649fb5b07d too. They expect the old blue dot. `composerUploads`, `pastedTextSend` and `BackgroundWorkDetails` each failed in some of the parallel runs and pass alone. `composerUploads` also fails now and then on 649fb5b07d. NOT RUN: Playwright specs, the packaged desktop app.

## Third round, on 5efe99c2bf

- A single approval, Computer Use or code cell request starts 10px below the line, like in the open list. Its text had 1px. Handoff, secret, sign-in and question cards already had the space and are unchanged. The space below stays.
- In the open list the active question had 4px too much above it since the second round. That is gone.
- While a question is active, the other requests in the open list sit 12px from the side edge, like in every other open list. Only those requests are padded, so the header does not move when the list opens.
- The composer of a single approval grows by 10px, 203 to 213. With a command of 40 options it is 347 to 357, because the command scrolls inside its own height limit.

Proof on this state: type check, ratchets and discipline pass. 1025 of 1025 unit tests in the touched folders pass. In 67 browser test files, 307 of 309 tests pass. `composerUploads` and `BranchSwitcher` failed in the parallel run and pass 3 of 3 alone. NOT RUN: Playwright specs, the packaged desktop app.

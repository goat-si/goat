# Answer a waiting task in the bot's side panel, and filter Activity by its counts (#7221)

## Goal
A person who opens a "Needs you" task from a bot's Activity answers it right there, on this machine or on the worker's own,
or is told where to answer. The counts above the list filter it, and pressing one again gives the full list back.

## Baseline & Audit Evidence
Baseline `2634dfb3092`, rebased onto `f8beaae65c` before the pull request (2026-12-24). Observed in the code and in screenshots of the demo host:
- `apps/web/src/bot-home/WorkerPanel.tsx` printed `card.needsYou.summary` as text and had no answer control.
- `apps/web/src/slot-features/bot-inspector/BotActivityBuckets.tsx` drew the counts as pill-shaped `<li>` items.
- `apps/web/src/requests/useDock.tsx` paged older lines with the bare thread id, which finds nothing for a remote thread.

## Decisions
- The panel mounts `useComposerDock`, the request dock of the thread and bot chat (`WorkerAnswerDock.tsx`). No new wire code.
- Its draft scope is its own. Under the thread's scope the thread composer would take its unsent message for the answer.
- A text box shows only for a question. In a thread a typed "yes" accepts an approval, while the bare dock declines it and
  passes the words on, so approvals and the other cards keep to their buttons. Redirecting by text stays in the thread.
- The 1-9 option keys listen on the whole document and belong to the chat beside the panel. The panel hides their hints and
  keeps a digit pressed on its controls from reaching that chat.
- A request whose item is on an older page can only be dismissed, so "Answer in thread" shows beside it. A usage limit has
  no answer and points to the thread, where its recovery is.
- One classifier in `botActivity.ts` feeds both the counts and the filter, so a filtered list always matches its count. A
  ledger row leaves with its card. Left behind, the Tasks list would draw it again as work of its own.
- The workspace keeps the filter with the open inspector tab, so Back from a task returns to it. A bucket that empties drops
  the filter and leaves the open tab alone. The Done filter lists every finished task.
- Once a request is answered its controls leave. Focus that was on them goes to the panel's title.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/bot-activity-needs-you-answer-7221` | #7221 lane | web, 9 locales, tests | see the pull request (2026-12-24) |

## Verification Proofs
On the branch, 2026-12-24:
- New tests against the baseline code: 15 failed. With the change they pass.
- Vitest `unit` and `unit-compiled` over bot-home, slot-features, app, requests, dock, inbox, agents, threads and i18n: 1,517
  passed, 3 skipped.
- Playwright `e2e/bot-activity-needs-you.spec.ts`: 9 passed (Light and Dark, a 620px high window, contrast at least 4.5:1,
  focus after an answer, general bot work).
- Web typecheck, `check:i18n` (0 problems), `check:ratchets` and `check-entry-bundle.mjs` passed.
- Independent plan audit: round 1 found four P1, folded in or withdrawn. Round 2 passed with 0 P0 and 0 P1.
- Independent final review, round 1: one P1 (an emptied filter switched the open tab to Activity) and two P2 (button
  styles in general bot work, focus after an answer). All fixed, each with a test.

NOT RUN: a real second machine. The remote path is covered by tests that check the command names the worker's machine.

## Open Gaps
- `e2e/bot-chat-activity-redesign.spec.ts` counts task rows before they are drawn and fails on the baseline too (10 of 10
  repeats at line 59 on both). It needs a wait for the first row.
- The next-question shortcut reaches a loaded request in the docked panel. It skips "Answer in thread" and the narrow overlay.

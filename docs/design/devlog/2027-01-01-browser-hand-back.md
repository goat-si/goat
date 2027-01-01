# Handing a browser tab back to the agent

After "Take over" and "Hand back" on a tab of the desktop app, the tab stayed with the person for the host until the agent claimed it. The
host therefore refused Done on a CAPTCHA every time (`crates/goat2-host-screen/src/screen/handoff_lease.rs`).

## Decisions

- **Handing a tab back returns it at once** and reports that to the host, like the end of a click or of typing. The agent has to observe
  the page before it acts.
- **Only the person can hand a tab back.** The app also ends takeovers by itself: a request closes, a run is stopped, a thread leaves the
  page, or the page of the tab goes away. Somebody may still be typing then, so nothing changes there and the agent has to claim the tab. The
  page sends `handedBack` with "Hand back" and the "Resume" of a browser tab only, and a missing value means no.
- **Not while a person acts** in the page, here or through a live picture on another machine.
- **Handing back works after the page was replaced.** The app had already forgotten the takeover then, while its bar was still shown.

## Known limits

- "Hand back" sends the release and the answer to an open request over two connections. When the answer arrives first, the host can still
  refuse it once. For a CAPTCHA the change that adds its own card (#8213) ends this: "Hand back" no longer answers it, and the card tries
  again.
- The bar of a takeover stays after the page was replaced, until the person presses it. Within 3 seconds after typing in the new page (0.75
  after a click) the press ends the bar, and the agent has to claim the tab.

## Follow-up

Resuming a desktop app, based on #8232:

- "Resume" on the card of a desktop app leaves the browser tabs the person took over with the person. #8232 still ended those takeovers
  without a hand-back. A tab with a CAPTCHA then had no "Resume", and Done stayed refused.
- Every browser card shows "Resume" while the person holds its tab, also after the call of the agent ended. Stage Mode does the same.
  Before, such a card read "Stopped" and had no way to hand the tab back.
- The card of a held tab does not fade.
- A held popup gets a plain card when its own card has expired. The bar above a page knows only the tabs of the panel, so a popup has no
  other "Resume". The card ends when the popup closes.
- "Stop all" holds every browser tab. Each tab then needs its own "Resume".
- Known limit: Stage Mode does not show the plain card of an expired popup. It is in the card stack.
- The type in `packages/contracts/src/ipc.ts` knows `handedBack` since #8232.
- Five changes were removed one at a time. Each time a test of the preview cards failed.
- NOT RUN: the packaged desktop app, a real popup, the whole web suite.

## Proof

On `cedee91cf4`, based on goat2 `51cca23a12`:

- Typecheck of the desktop and web app, `check-discipline`, `check:ratchets`, `lint:oxlint`, `check:i18n`, `check:parity` and `check:frontend` pass.
- `src/preview` and `src/screen` of the desktop app on Node 22: 691 of 696 pass, 2 fail and 2 are cancelled. The same four fail on goat2.
- `src/browser` and `src/preview-sessions` of the web app: 476 of 477 pass. `FinalScreenshotCard.test.tsx` fails, as it did on goat2 before.
- Each guard was taken out once, and a test failed each time.
- An independent review passed. A first version returned the tab at every end of a takeover, also while the person was typing, and was replaced.

NOT RUN: the packaged app, a real CAPTCHA, two windows, a paired phone, the web build, the full web suite.

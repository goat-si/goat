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
- The card of a held tab shows "Resume" also after the call of the agent ended, in the card stack and in Stage Mode. Before, it read
  "Stopped" and had no way to hand the tab back. It does not fade either.
- "Stop" and "Take over" on the card of a popup now name the popup as the desktop app does, `[…, "tab-1"]:popup:1`. Without a live cursor the web
  app sent `[…, "tab-1:popup:1"]`, which the desktop app does not know, so the popup was not held there.
- A held popup gets a plain card when its own card has expired. The bar above a page knows only the tabs of the panel, so a popup has no
  other "Resume". The button that shows the cards stays as long as the thread has such a popup.
- An ended card that does not know its tab shows no "Resume". It would hand back another tab of the thread.
- The type in `packages/contracts/src/ipc.ts` knows `handedBack` since #8232.

Known limits:

- Stage Mode does not show the plain card of an expired popup.
- When a popup closes while the window has no connection to the host, its plain card stays until the person presses "Resume".

NOT RUN: the packaged desktop app, a real popup, the whole web suite.

## Control taken in Stage Mode

A press into the page in Stage Mode takes control of the tab on the host. The host ends that control when the person gives it back, when
the connection ends, and when the last picture stream of the thread on that connection ends. It does not report the last case. Based on
goat2 `bccea66027`:

- When the call of the agent ended, the card read "Stopped". "Resume" was gone and the page took no more input, also in the middle of
  typing. Now the person keeps the page and "Resume".
- Stage Mode shows the picture of the held tab from the card as it was when control was taken, also when the card expired or came back
  under another id or label. So the stream does not restart, and the host keeps the control. The title follows the current card.
- Known limit: a hidden window has no stream, so the host ends the control. Stage Mode still says "you're in control", and the host refuses
  every press and key until the person presses "Resume" and takes control again. The host has to report this.
- The title of a held popup whose card expired is the one from the moment control was taken.
- NOT RUN: the packaged desktop app, a live host, a real popup, the whole web suite.

## Proof

On `cedee91cf4`, based on goat2 `51cca23a12`:

- Typecheck of the desktop and web app, `check-discipline`, `check:ratchets`, `lint:oxlint`, `check:i18n`, `check:parity` and `check:frontend` pass.
- `src/preview` and `src/screen` of the desktop app on Node 22: 691 of 696 pass, 2 fail and 2 are cancelled. The same four fail on goat2.
- `src/browser` and `src/preview-sessions` of the web app: 476 of 477 pass. `FinalScreenshotCard.test.tsx` fails, as it did on goat2 before.
- Each guard was taken out once, and a test failed each time.
- An independent review passed. A first version returned the tab at every end of a takeover, also while the person was typing, and was replaced.

NOT RUN: the packaged app, a real CAPTCHA, two windows, a paired phone, the web build, the full web suite.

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

- "Resume" on the card of a desktop app, after everything on this machine was stopped, also ends the takeovers of browser tabs in that
  thread. It no longer reports those tabs as handed back, so the agent has to claim them.
- Known limit: when such a tab shows a CAPTCHA, the host still refuses Done, and the tab has no "Resume" any more. The person presses "Take
  over" and "Resume" on the card of the tab, or the agent claims the tab.
- Leaving those tabs with the person was tried and dropped. The card of a stopped popup has no "Resume", so the popup stayed blocked.
- The type in `packages/contracts/src/ipc.ts` knows `handedBack`.
- The test of the preview cards fails when "Resume" on a desktop card reports the tabs as handed back. Based on goat2 `aee688e6c9`.
- NOT RUN: the packaged desktop app, a real popup, the whole web suite.

## Proof

On `cedee91cf4`, based on goat2 `51cca23a12`:

- Typecheck of the desktop and web app, `check-discipline`, `check:ratchets`, `lint:oxlint`, `check:i18n`, `check:parity` and `check:frontend` pass.
- `src/preview` and `src/screen` of the desktop app on Node 22: 691 of 696 pass, 2 fail and 2 are cancelled. The same four fail on goat2.
- `src/browser` and `src/preview-sessions` of the web app: 476 of 477 pass. `FinalScreenshotCard.test.tsx` fails, as it did on goat2 before.
- Each guard was taken out once, and a test failed each time.
- An independent review passed. A first version returned the tab at every end of a takeover, also while the person was typing, and was replaced.

NOT RUN: the packaged app, a real CAPTCHA, two windows, a paired phone, the web build, the full web suite.

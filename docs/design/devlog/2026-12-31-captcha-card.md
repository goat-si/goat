# The card for a CAPTCHA

The card in the composer and the Inbox when the agent meets a CAPTCHA. The host side is in
`2026-12-31-browser-captcha-handoff.md`: it keeps the agent away from the tab, looks at the page when the person chooses Done, and wakes
the agent.

## Decisions

- **Its own card, chosen by `need: "captcha"` and a browser target.** The general card called every browser handoff a sign-in, and its
  "Take over" opened nothing.
- **"Solve in browser" shows the agent's own tab as it is.** Loading it again would replace the CAPTCHA.
- **The card takes no lasting hold on the tab.** The host refuses Done until such a hold is handed back. A click or a key
  press returns by itself after at most three seconds, so Done tries again for four.
- **The picture of a tab is asked for by the host's whole tab id**, and its control is released before Done.
- **A tab in the person's own Chrome, on another machine or in a browser without a window is not opened here.** The card says where to
  go. The browser panel would open an empty tab.
- **No Done for a thread on another machine.** The host takes it only from its own window and its own phones.
- **The card sends Done itself.** The composer and the Inbox replace or drop the reason of the host, and here the person needs it.
- **"Hand back" on a browser tab or its preview card does not answer a CAPTCHA any more.** It only returns the tab.
- **A chunk of its own**, like the sign-in card of an MCP server, because few threads need it.

## Known limits

- In a browser without the desktop app the person still chooses "Take control" above the picture of the tab.
- The reasons are matched by the English text of the host, because all of them have the same code. A new text is shown as it is.
- A host that does not name the need still gets the general card.
- After "Take over" on the preview card of the tab, Done is refused until the person presses "Resume" on that card or above the
  page. Since #8215 the desktop app then reports the tab as returned. "Resume" on the card of a desktop app does
  not do this.
- The Inbox moves on when the feed says that the request is closed, not right after Done.
- "Return to bot" in Bot Chat still answers the first open handoff, also a CAPTCHA. The host looks at the page there too.
- The picture of a tab can stand beside an older tab of the panel that was registered under the short id and stays empty.

## Proof

On `96edb663e8`, with goat2 `51cca23a12` merged in, which holds the host side:

- `typecheck`, the web build with the entry bundle, `check-discipline`, `check:ratchets`, `lint:oxlint`, `check:i18n`, `check:parity` and
  `check:frontend` pass.
- 1,885 of 1,886 unit tests of the dock, inbox, browser, preview, language, request, bot, UI state and chat folders pass.
  `FinalScreenshotCard.test.tsx` fails, as it did on goat2 `0bcbb62fd1` on this machine.
- An independent review passed on `5747b97305`, before the merge. The merge changed none of the files of this change, and the host and
  desktop files behind it landed as they were reviewed. The review ran the desktop code for input and tab ownership with a controlled
  clock: a click returns the tab after 750 ms and typing after 3 seconds.
- Two earlier versions failed the review. In the first, Done could never succeed in the desktop app.

NOT RUN: the full web suite, the packaged app, a real CAPTCHA, an attached Chrome, a paired phone, a second machine, a screen reader.

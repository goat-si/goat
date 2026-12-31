# The card for a CAPTCHA

The card in the composer and the Inbox when the agent meets a CAPTCHA. The host side is in
`2026-12-31-browser-captcha-handoff.md`: it keeps the agent away from the tab, looks at the page when the person chooses Done, and wakes
the agent.

## Decisions

- **Its own card, chosen by `need: "captcha"` and a browser target.** The general card called every browser handoff a sign-in, and its
  "Take over" opened nothing.
- **"Solve in browser" shows the agent's own tab as it is.** Loading it again would replace the CAPTCHA.
- **Done gives the tab back first and then asks the host**, because the host refuses Done while a person has the tab. That holds for a tab
  of this window and for the picture of a tab on another machine.
- **A tab in the person's own Chrome is not opened here.** The card says where it is. A tab that this window does not know gets no button,
  because the browser panel would open an empty tab.
- **The card sends Done itself.** The composer and the Inbox replace or drop the reason of the host, and here the person needs it: the
  CAPTCHA is still there, the tab is in use, or this device may not confirm.
- **A chunk of its own**, like the sign-in card of an MCP server, because few threads need it.

## Known limits

- In a browser without the desktop app the person still chooses "Take control" above the picture of the tab.
- The reasons are matched by the English text of the host, because all of them have the same code. A new text is shown as it is.
- A host that does not name the need still gets the general card.
